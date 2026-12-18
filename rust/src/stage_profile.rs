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

/// Snapshot the trace before the enclosing output directory is committed.
/// Close pending spans at the same timestamp without mutating the live trace.
pub fn snapshot() -> Result<Vec<u8>, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Profile {
        schema_version: &'static str,
        wall_ns: u64,
        spans: Vec<Timing>,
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
