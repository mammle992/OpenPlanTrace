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
    alias_pens: HashSet<usize>,
    core_glyphs: HashMap<usize, [f64; 4]>,
    cores: Vec<(String, u64, [Point; 4])>,
    fills: Vec<(String, u64, Vec<Point>)>,
    pairs: Vec<(String, String, u64, [Point; 4])>,
    junction_tiles: Vec<(String, String, u64, [Point; 4])>,
    junction_masks: Vec<(u64, [f64; 4])>,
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

// Keep this ledger independent of the legacy panel selection and budget.
// Only accept simple convex stock. In particular a four-point folded path
// or a compound hole cannot certify the material inside its bounding box.
fn core_quad(ps: &[Point]) -> Option<[Point; 4]> {
    let ps = if ps.len() == 5 && ps.first() == ps.last() {
        &ps[..4]
    } else {
        ps
    };
    let q: [Point; 4] = ps.try_into().ok()?;
    let e: [Point; 4] = std::array::from_fn(|i| q[(i + 1) % 4] - q[i]);
    let turn = e[0].cross(e[1]);
    if !q.iter().all(|v| v.finite()) || turn.abs() < 1e-8 {
        return None;
    }
    for i in 0..4 {
        let a = e[i];
        let b = e[(i + 1) % 4];
        if a.cross(b) * turn <= 0. || a.unit().dot(b.unit()).abs() > 0.73 {
            return None;
        }
    }
    let (a, b) = (e[0].norm(), e[1].norm());
    let long = usize::from(b > a);
    let axis = e[long].unit();
    let t = axis.cross(e[1 - long]).abs();
    (a.max(b) >= 2. * a.min(b)
        && t > 1e-6
        && axis.cross(e[long + 2]).abs() <= 0.05 * t
        && [1 - long, 3 - long]
            .into_iter()
            .all(|i| axis.dot(e[i]).abs() <= 1.05 * t))
    .then_some(q)
}

pub(super) fn validate_cores(
    v: &FinishVisibility,
    page: u32,
    sources: &HashMap<&str, &crate::model::Primitive>,
) -> Result<(), String> {
    if v.inset_core_ids
        .iter()
        .any(|id| v.visible_core_ids.binary_search(id).is_ok())
    {
        return Err("duplicate wall core evidence".into());
    }
    for ids in [&v.visible_core_ids, &v.inset_core_ids] {
        if !ids.is_empty()
            && (v.status != VisibilityStatus::Available
                || ids.len() > LIMIT
                || ids.windows(2).any(|w| w[0] >= w[1])
                || ids.iter().any(|id| {
                    pdf_source_order(id, page).is_none()
                        || id.contains(":clip:")
                        || !sources.get(id.as_str()).is_some_and(|p| {
                            matches!(&p.shape,
                Shape::Polyline{points,closed:true,filled:true} if core_quad(points).is_some())
                        })
                }))
        {
            return Err("invalid visible wall core evidence".into());
        }
    }
    Ok(())
}

impl Candidates {
    pub(super) fn dark_mark(&self, index: usize, order: u64) -> bool {
        self.pens.contains(&index) || self.ink.contains(&order)
    }
}

impl PaintHistory {
    // Single explicitly positioned CID glyphs are bounded independently.
    // Do not change the older material and profile ledgers.
    pub(crate) fn core_glyph(&mut self, index: usize, bounds: [f64; 4]) {
        if self.panels.core_glyphs.len() < LIMIT {
            self.panels.core_glyphs.insert(index, bounds);
        }
    }

    pub(crate) fn protect_core_pen(&mut self, first: usize) {
        if self
            .panels
            .alias_pens
            .len()
            .saturating_add(self.events.len().saturating_sub(first))
            <= MAX_RECEIPTS
        {
            self.panels.alias_pens.extend(first..self.events.len());
        }
    }
    pub(crate) fn record_core(&mut self, id: &str, order: u64, ps: &[Point]) {
        if self.panels.cores.len() <= LIMIT
            && let Some(q) = core_quad(ps)
        {
            self.panels.cores.push((id.into(), order, q));
        }
    }

    pub(super) fn visible_cores(&self) -> Option<(Vec<String>, Vec<String>)> {
        let c = &self.panels;
        if self.exhausted || c.cores.len() > LIMIT {
            return None;
        }
        let mut budget = MAX_WORK;
        let mut ids = Vec::new();
        let mut inset = Vec::new();
        for (id, order, q) in &c.cores {
            let mut exposed = |q: &[Point; 4]| -> Option<bool> {
                let bounds = bbox(q)?;
                budget = budget.checked_sub(self.events.len())?;
                for (i, e) in self.events.iter().enumerate() {
                    if e.order <= *order
                        || !overlaps(bounds, e.bounds)
                        || e.neutral_black
                        || c.ink.contains(&e.order)
                        || c.pens.contains(&i)
                        || c.alias_pens.contains(&i)
                        || c.core_glyphs.get(&i).is_some_and(|&b| !overlaps(bounds, b))
                        || c.text.get(&i).is_some_and(|&b| !overlaps(bounds, b))
                    {
                        continue;
                    }
                    if event_hits(q, e, &mut budget).ok()? {
                        return Some(false);
                    }
                }
                Some(true)
            };
            if exposed(q)? {
                ids.push(id.clone());
            } else if let Some(body) = crate::placement::overprinted_cores::inset_corners(*q)
                && exposed(&body)?
            {
                inset.push(id.clone());
            }
        }
        ids.sort_unstable();
        inset.sort_unstable();
        Some((ids, inset))
    }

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

    pub(crate) fn record_junction_tile(
        &mut self,
        a: String,
        b: String,
        order: u64,
        corners: [Point; 4],
    ) {
        if self.panels.junction_tiles.len() <= 512 {
            self.panels.junction_tiles.push((a, b, order, corners));
        }
    }

    pub(crate) fn junction_mask(&mut self, order: u64, bounds: [f64; 4]) {
        let c = &mut self.panels;
        if !c.junction_tiles.is_empty() && c.junction_masks.len() <= LIMIT {
            c.junction_masks.push((order, bounds));
        }
    }
    pub(super) fn visible_junction_tiles(&self) -> Option<Vec<VisiblePanel>> {
        let tiles = &self.panels.junction_tiles;
        let masks = &self.panels.junction_masks;
        if self.exhausted || masks.len() > LIMIT || !(3..=512).contains(&tiles.len()) {
            return None;
        }
        let mut work = MAX_WORK / 4;
        let mut result = vec![];
        'tile: for (a, b, order, corners) in tiles {
            let bounds = bbox(corners)?;
            work = work.checked_sub(self.events.len() + masks.len())?;
            if masks
                .iter()
                .any(|&(later, mask)| later > *order && overlaps(mask, bounds))
            {
                continue;
            }
            for e in &self.events {
                // Same-operation native fill and matching seam were checked
                // in paired_stock. Never exempt a later white pen, image,
                // uncertain paint, or an internal cut missing both faces.
                if e.order > *order
                    && !e.neutral_black
                    && overlaps(bounds, e.bounds)
                    && event_hits(corners, e, &mut work).ok()?
                {
                    continue 'tile;
                }
            }
            result.push(VisiblePanel {
                source_ids: vec![a.clone(), b.clone()],
                corners: *corners,
            });
        }
        (result.len() >= 3).then_some(result)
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
    if v.visible_panels.is_empty() && v.visible_junction_tiles.is_empty() {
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
    if !v.visible_junction_tiles.is_empty() {
        if !(3..=512).contains(&v.visible_junction_tiles.len()) {
            return Err(ERR.into());
        }
        let mut prior = None;
        for t in &v.visible_junction_tiles {
            let [a, b] = t.source_ids.as_slice() else {
                return Err(ERR.into());
            };
            let (Some((oa, None, false, pa)), Some((ob, None, false, pb))) = (source(a), source(b))
            else {
                return Err(ERR.into());
            };
            if oa != ob
                || prior.is_some_and(|before| before >= oa)
                || !a.ends_with(":subpath:1")
                || !b.ends_with(":subpath:2")
                || paired_fill::rectangle(pa, pb) != Some(t.corners)
            {
                return Err(ERR.into());
            }
            prior = Some(oa);
        }
    }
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
