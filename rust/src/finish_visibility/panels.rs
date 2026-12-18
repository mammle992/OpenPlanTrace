//! Finite opaque material from native fills. No change to the legacy stock
//! inventory or its budget. A later cover retires the entire affected cell.
use super::*;
use crate::placement::{paired_fill, slabs};
#[cfg(test)]
mod tests;

const LIMIT: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisiblePanel {
    pub source_ids: Vec<String>,
    pub corners: [Point; 4],
}

#[derive(Clone, Default, Debug)]
pub(super) struct Candidates {
    fills: Vec<(String, u64, Vec<Point>)>,
    pairs: Vec<(String, String, u64, [Point; 4])>,
    ink: HashSet<u64>,
    text: HashMap<usize, [f64; 4]>,
    pens: HashSet<usize>,
    ticks: HashMap<usize, [Point; 2]>,
    cost: usize,
}

/// A perpendicular hatch line ending outside material may project its pen
/// cap over the outline. Test the actual pen footprint. Never disregard a
/// centerline entering the body, a longitudinal line or an end cut.
fn edge_contact([a, b]: [Point; 2], bounds: [f64; 4], pen: [f64; 4]) -> bool {
    let [x, y, r, bottom] = bounds;
    let vertical = bottom - y > r - x;
    let local = |p: Point| if vertical { (p.y, p.x) } else { (p.x, p.y) };
    let (u, v) = local(a);
    let (w, z) = local(b);
    let (start, low) = local(Point::new(x, y));
    let (end, high) = local(Point::new(r, bottom));
    let (a0, b0) = local(Point::new(pen[0], pen[1]));
    let (a1, b1) = local(Point::new(pen[2], pen[3]));
    let gauge = high - low;
    let rounding = (gauge * 0.001).min(0.002);
    u == w
        && v != z
        && a0 >= start
        && a1 <= end
        && a1 - a0 <= gauge * 0.3
        && ((v.max(z) <= low + rounding && b1 <= low + gauge * 0.15)
            || (v.min(z) >= high - rounding && b0 >= high - gauge * 0.15))
}

impl PaintHistory {
    // A later, independently opaque dark fill cannot punch a light opening
    // in an earlier section. Its geometry still participates in conflict checks.
    pub(crate) fn panel_ink(&mut self, order: u64) {
        if self.panels.ink.len() < MAX_RECEIPTS {
            self.panels.ink.insert(order);
        }
    }

    pub(crate) fn panel_pen(&mut self, first: usize) {
        if self
            .panels
            .pens
            .len()
            .saturating_add(self.events.len().saturating_sub(first))
            <= MAX_RECEIPTS
        {
            self.panels.pens.extend(first..self.events.len());
        }
    }

    pub(crate) fn panel_tick(&mut self, first: usize, a: Point, b: Point) {
        if self.events.len() == first + 1 && self.panels.ticks.len() < MAX_RECEIPTS {
            self.panels.ticks.insert(first, [a, b]);
        }
    }

    pub(crate) fn panel_text(&mut self, index: usize, bounds: [f64; 4]) {
        if self.panels.text.len() < LIMIT {
            self.panels.text.insert(index, bounds);
        }
    }

    pub(crate) fn record_panel(&mut self, id: &str, order: u64, ps: &[Point]) {
        if self.panels.fills.len() > LIMIT || !(3..=97).contains(&ps.len()) {
            return;
        }
        // Bevelled pen footprints are numerous, but cannot form inscribed
        // orthogonal cells. Keep them out of the optional evidence budget.
        if ps.len() > 5
            && ps.windows(2).any(|w| {
                let d = w[1] - w[0];
                d.x.abs().min(d.y.abs()) > 0.02 * d.x.abs().max(d.y.abs())
            })
        {
            return;
        }
        self.panels.cost = self.panels.cost.saturating_add(ps.len() * ps.len());
        if self.panels.cost <= MAX_WORK / 8 {
            self.panels.fills.push((id.into(), order, ps.to_vec()));
        }
    }

    pub(crate) fn record_panel_pair(&mut self, a: String, b: String, order: u64, q: [Point; 4]) {
        if self.panels.pairs.len() <= LIMIT {
            self.panels.pairs.push((a, b, order, q));
        }
    }

    pub(super) fn visible_panels(&self) -> Option<Vec<VisiblePanel>> {
        let c = &self.panels;
        if self.exhausted || c.fills.len() + c.pairs.len() > LIMIT || c.cost > MAX_WORK / 8 {
            return None;
        }
        let mut work = MAX_WORK;
        let mut panels = Vec::new();
        let mut add = |source_ids: Vec<String>, order: u64, corners: [Point; 4]| -> Option<()> {
            let bounds = bbox(&corners)?;
            work = work.checked_sub(self.events.len())?;
            for (index, e) in self.events.iter().enumerate() {
                if e.order <= order
                    || e.neutral_black
                    || !overlaps(bounds, e.bounds)
                    || c.ink.contains(&e.order)
                    || c.pens.contains(&index)
                    || c.text.get(&index).is_some_and(|&r| !overlaps(bounds, r))
                    || (source_ids.len() == 2
                        && c.ticks
                            .get(&index)
                            .is_some_and(|&p| edge_contact(p, bounds, e.bounds)))
                {
                    continue;
                }
                if event_hits(&corners, e, &mut work).ok()? {
                    return Some(());
                }
            }
            if panels.len() >= LIMIT {
                return None;
            }
            panels.push(VisiblePanel {
                source_ids,
                corners,
            });
            Some(())
        };
        for (id, order, ps) in &c.fills {
            for q in slabs::inscribed(ps) {
                add(vec![id.clone()], *order, q)?;
            }
        }
        for (a, b, o, q) in paired_fill::pairs(&c.fills)
            .into_iter()
            .chain(c.pairs.iter().cloned())
        {
            add(vec![a, b], o, q)?;
        }
        Some(panels)
    }
}

pub(super) fn validate(
    v: &FinishVisibility,
    page: u32,
    sources: &HashMap<&str, &crate::model::Primitive>,
) -> Result<(), String> {
    const ERR: &str = "invalid visible wall section";
    if v.visible_panels.is_empty() {
        return Ok(());
    }
    if v.status != VisibilityStatus::Available || v.visible_panels.len() > LIMIT {
        return Err(ERR.into());
    }
    let mut work = MAX_WORK / 8;
    let mut seen = HashSet::new();
    let mut cache = HashMap::new();
    let source = |id: &str| {
        let order = pdf_source_order(id, page)?;
        let p = sources.get(id)?;
        if id.contains(":clip:") {
            return None;
        }
        match &p.shape {
            Shape::Polyline {
                points,
                closed: true,
                filled,
            } if (3..=97).contains(&points.len()) => {
                Some((order, p.layer.as_deref(), *filled, points.as_slice()))
            }
            _ => None,
        }
    };
    for panel in &v.visible_panels {
        let q = panel.corners;
        if !seen.insert((&panel.source_ids, q.map(crate::placement::point_key))) {
            return Err(ERR.into());
        }
        match panel.source_ids.as_slice() {
            [id] => {
                let Some((_, None, true, ps)) = source(id) else {
                    return Err(ERR.into());
                };
                let cells = match cache.entry(id) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        work = work.checked_sub(ps.len() * ps.len()).ok_or(ERR)?;
                        e.insert(slabs::inscribed(ps))
                    }
                };
                if !cells.contains(&q) {
                    return Err(ERR.into());
                }
            }
            [a, b] => {
                let (oa, la, fa, pa) = source(a).ok_or(ERR)?;
                let (ob, lb, fb, pb) = source(b).ok_or(ERR)?;
                let adjacent = la.is_none() && fa && oa.checked_add(2) == Some(ob);
                let compound = la.is_some_and(paired_fill::accepts)
                    && !fa
                    && oa == ob
                    && a.ends_with(":subpath:1")
                    && b.ends_with(":subpath:2");
                if fa != fb
                    || la != lb
                    || !(adjacent || compound)
                    || paired_fill::rectangle(pa, pb) != Some(q)
                {
                    return Err(ERR.into());
                }
            }
            _ => return Err(ERR.into()),
        }
    }
    Ok(())
}
