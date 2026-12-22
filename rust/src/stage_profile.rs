//! Opt-in wall-clock spans for a single CLI scan. Timings never enter scan artifacts.
use serde::Serialize;
use std::{cell::RefCell, fs, io::Write, marker::PhantomData, path::Path, rc::Rc, time::Instant};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Timing {
    stage: &'static str,
    parent: Option<usize>,
    page: Option<u32>,
    start_ns: u64,
    end_ns: u64,
}

struct Trace {
    start: Instant,
    spans: Vec<Timing>,
    active: Option<usize>,
    routes: Vec<serde_json::Value>,
    omitted_routes: usize,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

impl Trace {
    fn now(&self) -> u64 {
        self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }
}

/// Run a profiled scan whose output transaction includes a timing snapshot.
pub fn capture_staged(scan: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    TRACE.with_borrow_mut(|state| {
        if state.is_some() {
            return Err("a stage profile is already active on this thread".to_string());
        }
        *state = Some(Trace {
            start: Instant::now(),
            spans: Vec::new(),
            active: None,
            routes: Vec::new(),
            omitted_routes: 0,
        });
        Ok(())
    })?;
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TRACE.with_borrow_mut(|state| *state = None);
        }
    }
    let _reset = Reset;
    scan()
}

/// Route diagnostics are optional, bounded, and never copy source text.
/// A bypass explains a routing decision, not the success of the fallback.
pub(crate) fn route(
    page: &crate::model::PageScan,
    route: &'static str,
    skipped: Option<&'static str>,
) {
    use serde_json::json;
    TRACE.with_borrow_mut(|state| {
        let Some(trace)=state.as_mut() else {return};
        if trace.routes.len()>=128 {trace.omitted_routes+=1; return}
        let decisions=page.placement_decisions.as_deref().unwrap_or_default();
        let held=page.withheld_walls.as_deref().unwrap_or_default();
        let mut items=Vec::new();
        let short=|s:&str| s.chars().take(96).collect::<String>();
        let mut total=0;
        for d in decisions {
            if d.status==crate::placement::WallStatus::Ready {continue}
            total+=1;
            if items.len()<32 {
                items.push(json!({"wallId":short(&d.wall_id),"status":d.status,"reason":d.reason,
                    "sourceIds":d.support_source_ids.iter().take(4).map(|x|short(x)).collect::<Vec<_>>()}));
            }
        }
        for d in held.iter().take(32-items.len()){
            items.push(json!({"wallId":short(&d.wall.id),"status":"Withheld","reason":d.reason,
                "sourceIds":d.witness_source_ids.iter().take(4).map(|x|short(x)).collect::<Vec<_>>()}));
        }
        trace.routes.push(json!({"pageNumber":page.page_number,"route":route,
            "inputRoute":page.pdf_input.as_ref().map(|p|&p.route),
            "pairedBypass":skipped,"primitiveCount":page.primitives.len(),
            "readyCount":decisions.len()-total,"unplacedCount":total+held.len(),
            "omitted":total+held.len()-items.len(),"examples":items,
            "workLimitWarnings":page.warnings.iter().filter(|s|s.contains("budget")||s.contains("limit")).count()}));
    });
}

/// Snapshot the trace before the enclosing output directory is committed.
/// Close pending spans at the same timestamp without mutating the live trace.
pub fn snapshot() -> Result<Vec<u8>, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Profile<'a> {
        schema_version: &'static str,
        wall_ns: u64,
        spans: Vec<Timing>,
        routes: &'a [serde_json::Value],
        omitted_routes: usize,
    }
    TRACE.with_borrow(|state| {
        let trace = state.as_ref().ok_or("no active stage profile")?;
        let wall_ns = trace.now();
        let mut spans = trace.spans.clone();
        let mut active = trace.active;
        while let Some(i) = active {
            spans[i].end_ns = wall_ns;
            active = spans[i].parent;
        }
        serde_json::to_vec(&Profile {
            schema_version: "openplantrace.rust.stage-profile.v1",
            wall_ns,
            routes: &trace.routes,
            omitted_routes: trace.omitted_routes,
            spans,
        })
        .map_err(|e| e.to_string())
    })
}

/// Reserve an external timing file before scanning so a conflict cannot
/// turn a successfully published bundle into a failed command.
pub fn capture(path: &Path, scan: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("stage profile directory: {e}"))?;
    }
    let mut file = fs::File::create_new(path)
        .map_err(|e| format!("could not reserve stage profile {}: {e}", path.display()))?;
    let result = capture_staged(|| {
        scan()?;
        file.write_all(&snapshot()?)
            .and_then(|_| file.flush())
            .map_err(|e| format!("scan outputs were written, but the stage profile failed: {e}"))
    });
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

pub struct Span {
    index: Option<usize>,
    thread_bound: PhantomData<Rc<()>>,
}

pub fn scope(stage: &'static str) -> Span {
    Span {
        index: begin(stage, None),
        thread_bound: PhantomData,
    }
}

pub(crate) fn page(stage: &'static str, number: u32) -> Span {
    Span {
        index: begin(stage, Some(number)),
        thread_bound: PhantomData,
    }
}

fn begin(stage: &'static str, page: Option<u32>) -> Option<usize> {
    TRACE.with_borrow_mut(|state| {
        let trace = state.as_mut()?;
        let parent = trace.active;
        let index = trace.spans.len();
        trace.spans.push(Timing {
            stage,
            parent,
            page: page.or_else(|| parent.and_then(|i| trace.spans[i].page)),
            start_ns: trace.now(),
            end_ns: 0,
        });
        trace.active = Some(index);
        Some(index)
    })
}

impl Span {
    pub fn next(&mut self, stage: &'static str) {
        self.end();
        self.index = begin(stage, None);
    }

    fn end(&mut self) {
        if let Some(index) = self.index.take() {
            TRACE.with_borrow_mut(|state| {
                let trace = state.as_mut().expect("active timing trace");
                debug_assert_eq!(trace.active, Some(index));
                trace.spans[index].end_ns = trace.now();
                trace.active = trace.spans[index].parent;
            });
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        self.end();
    }
}
