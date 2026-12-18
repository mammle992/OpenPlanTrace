//! An authored pocket has three distinct parts: a clear threshold, the two
//! sides of the hollow cassette and solid wall behind it. The white cuts
//! and all three visible parts of the U-shaped paint are independent proof.
use super::*;
use crate::placement::slider::PocketPair;

const PREFIX: &str = "pocket-frame:";
const REASON: WallReason = WallReason::SourceBoundedSlidingFrame;

fn eligible(o: &Opening) -> bool {
    o.evidence == OpeningEvidence::AuthoredPocketSlidingDoor
        && !crate::openings::pocket_sliding::review_only(o)
        && o.kind == OpeningKind::Door
        && o.operation == "Sliding"
}

#[derive(Clone, Copy)]
struct Stock {
    rough: Quad,
    chase: Quad,
    heel: Quad,
    short: bool,
}

struct Group {
    rails: [Flank; 2],
    stop: Flank,
    back: Flank,
    existing: [Option<String>; 2],
}

impl Group {
    fn fresh(&self) -> impl Iterator<Item = &Flank> {
        self.rails.iter().chain(
            [&self.stop, &self.back]
                .into_iter()
                .zip(&self.existing)
                .filter_map(|(body, existing)| existing.is_none().then_some(body)),
        )
    }
}

fn bounds(axis: Axis, q: Quad) -> [f64; 4] {
    let p = q.map(|p| axis.local(p));
    let x = p.map(|p| p.x);
    let y = p.map(|p| p.y);
    [
        x.into_iter().fold(f64::INFINITY, f64::min),
        x.into_iter().fold(f64::NEG_INFINITY, f64::max),
        y.into_iter().fold(f64::INFINITY, f64::min),
        y.into_iter().fold(f64::NEG_INFINITY, f64::max),
    ]
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

// No plane may be inferred from a door's nominal width. The stop is
// measured on its own paint and faces, entirely outside the white cut.
fn measure(
    o: &Opening,
    source: &str,
    stock: Stock,
    ink: &Layer<'_>,
    ready: &[&Wall],
) -> Option<Group> {
    let axis = Axis {
        origin: o.start,
        unit: (o.end - o.start).unit(),
    };
    let normal = Point::new(-axis.unit.y, axis.unit.x);
    let p = |x, y| o.start + axis.unit * x + normal * y;
    let [jamb, mouth, outer_lo, outer_hi] = bounds(axis, stock.rough);
    let [lip, rear, slot_lo, slot_hi] = bounds(axis, stock.chase);
    let [joint, end, lo, hi] = bounds(axis, stock.heel);
    let t = hi - lo;
    let eps = t * 1e-4;
    let eq = |a: f64, b: f64| (a - b).abs() <= eps;
    if !(t > 0.
        && jamb.abs() < 1e-7
        && (mouth - o.start.distance(o.end)).abs() < 1e-7
        && lip < mouth
        && mouth < rear
        && (rear - joint).abs() < 1e-7
        && end > rear
        && outer_lo < lo
        && lo < slot_lo
        && slot_lo < slot_hi
        && slot_hi < hi
        && hi < outer_hi
        && eq(lo, -hi)
        && eq(slot_lo, -slot_hi))
    {
        return None;
    }
    let make = |x0: f64, x1: f64, a: f64, b: f64, ids: BTreeSet<String>| Flank {
        start: p(x0, a.midpoint(b)),
        end: p(x1, a.midpoint(b)),
        width: b - a,
        ids,
        opening: o.id.clone(),
        core_shift: 0.,
    };
    let face = |side: f64, front: bool| {
        unique(ink.lines.iter().filter_map(|s| {
            let [a, b] = axis.ordered(s.a, s.b).map(|q| axis.local(q));
            (!s.outline_only
                && eq(a.y, side)
                && eq(b.y, side)
                && if front {
                    eq(b.x, 0.) && a.x <= -t
                } else {
                    eq(a.x, mouth) && b.x >= rear - eps
                })
            .then_some((s.id, a.x))
        }))
    };
    let cap = unique(ink.lines.iter().filter_map(|s| {
        let [a, b] = [s.a, s.b].map(|q| axis.local(q));
        (eq(a.x, 0.) && eq(b.x, 0.) && eq(a.y.min(b.y), outer_lo) && eq(a.y.max(b.y), outer_hi))
            .then_some(s.id)
    }))?;
    let (id, start) = unique(ink.paint.iter().filter_map(|(id, q)| {
        let [a, b, c, d] = bounds(axis, *q);
        (a <= -t
            && b.abs() <= 1e-7
            && (lo - c).abs() <= 1e-7
            && (hi - d).abs() <= 1e-7
            && q.iter().all(|&q| {
                let q = axis.local(q);
                (eq(q.x, a) || eq(q.x, b)) && (eq(q.y, c) || eq(q.y, d))
            }))
        .then_some((*id, a))
    }))?;
    let mut stop_ids = BTreeSet::from([cap.to_owned(), id.to_owned()]);
    for side in [outer_lo, outer_hi] {
        let (line, reach) = face(side, true)?;
        if reach > start + t * 0.15 {
            return None;
        }
        stop_ids.insert(line.to_owned());
    }
    let stop = make(0., start, lo, hi, stop_ids);
    let mut back_ids = BTreeSet::from([source.to_owned()]);
    let mut rail = |outer: f64, a: f64, b: f64| {
        let (line, _) = face(outer, false)?;
        back_ids.insert(line.to_owned());
        let edge = unique(ink.lines.iter().filter_map(|s| {
            let [u, v] = axis.ordered(s.a, s.b).map(|q| axis.local(q));
            let inner = if outer < 0. { b } else { a };
            // Hairline endpoints can be rounded independently. Keep both
            // solid extents on the paint and mask planes, never on the pen.
            (eq(u.y, inner) && eq(v.y, inner) && eq(u.x, lip) && (v.x - rear).abs() <= t * 0.001)
                .then_some(s.id)
        }))?;
        Some(make(
            mouth,
            rear,
            a,
            b,
            BTreeSet::from([source.to_owned(), line.to_owned(), edge.to_owned()]),
        ))
    };
    let rails = [rail(outer_lo, lo, slot_lo)?, rail(outer_hi, slot_hi, hi)?];
    let back = make(rear, end, lo, hi, back_ids);
    let existing = [(&stop, id), (&back, source)].map(|(f, proof)| {
        unique(ready.iter().filter(|w| {
            w.curve.is_none()
                && (w.thickness - f.width).abs() <= 1e-7
                && w.source_ids.iter().any(|i| i == proof)
                && [[w.start, w.end], [w.end, w.start]]
                    .iter()
                    .any(|[x, y]| x.distance(f.start) <= 1e-7 && y.distance(f.end) <= 1e-7)
        }))
        .map(|w| w.id.clone())
    });
    if !stock.short && existing[1].is_none() {
        return None;
    }
    Some(Group {
        rails,
        stop,
        back,
        existing,
    })
}

fn derive(page: &PageScan) -> Option<Vec<Group>> {
    if !page.openings.iter().any(eligible) {
        return Some(vec![]);
    }
    let index = Index::new(page);
    let mut receipts = HashMap::new();
    let mut protected = aperture_guard(page);
    for r in &page.pocket_stock {
        protected.push(r.pocket_outline);
        let Some(cut) = page
            .pocket_door_cuts
            .iter()
            .find(|c| c.pocket_paint_source_id == r.paint_source_id)
        else {
            continue;
        };
        protected.push(cut.outline);
        if r.visible_rails {
            receipts.insert(
                r.paint_source_id.as_str(),
                Stock {
                    rough: cut.outline,
                    chase: r.pocket_outline,
                    heel: r.outline,
                    short: false,
                },
            );
        }
    }
    for r in &page.short_pocket_cuts {
        protected.extend([r.rough, r.chase]);
        if r.visible_rails {
            let proof = r.geometry(page.page_number, &index.sources)?;
            receipts.insert(
                r.stock_source_id.as_str(),
                Stock {
                    rough: r.rough,
                    chase: r.chase,
                    heel: proof.heel,
                    short: true,
                },
            );
        }
    }
    if receipts.is_empty() {
        return Some(vec![]);
    }
    let occupied = existing_bodies(page, &index);
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_ref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready && d.placement_extent.is_none())
        .map(|(w, _)| w)
        .collect();
    let mut found = vec![];
    let mut work = MAX_WORK;
    for o in page.openings.iter().filter(|o| eligible(o)) {
        let Some((id, &receipt)) = unique(
            o.source_ids
                .iter()
                .filter_map(|id| Some((id, receipts.get(id.as_str())?))),
        ) else {
            continue;
        };
        let Some(ink) = index
            .sources
            .get(id.as_str())
            .and_then(|p| p.layer.as_deref())
            .and_then(|l| index.layers.get(l))
        else {
            continue;
        };
        work = work.checked_sub(
            ink.lines.len() * 7
                + ink.paint.len()
                + ready.len() * 2
                + occupied.len() * 6
                + protected.len() * 4,
        )?;
        let Some(group) = measure(o, id, receipt, ink, &ready) else {
            continue;
        };
        if occupied
            .iter()
            .any(|&p| overlaps(p, receipt.rough, 1e-7) || overlaps(p, receipt.chase, 1e-7))
            || group.fresh().any(|f| {
                let q = f.body();
                occupied
                    .iter()
                    .chain(&protected)
                    .any(|&p| overlaps(p, q, 1e-7))
            })
        {
            continue;
        }
        found.push(group);
    }
    work.checked_sub(found.len().checked_mul(found.len())?.checked_mul(16)?)?;
    let mut conflict = HashSet::new();
    for (i, g) in found.iter().enumerate() {
        for (j, h) in found[..i].iter().enumerate() {
            if g.fresh()
                .any(|a| h.fresh().any(|b| overlaps(a.body(), b.body(), 1e-7)))
            {
                conflict.extend([i, j]);
            }
        }
    }
    Some(
        found
            .into_iter()
            .enumerate()
            .filter_map(|(i, g)| (!conflict.contains(&i)).then_some(g))
            .collect(),
    )
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let groups = derive(page).unwrap_or_default();
    if groups.is_empty() {
        return Ok(());
    }
    let first = page.walls.len();
    let mut bodies = vec![];
    let mut rails = vec![];
    for group in groups {
        let mut supports = vec![];
        for (f, existing) in [group.stop, group.back].into_iter().zip(group.existing) {
            supports.push(existing.unwrap_or_else(|| {
                bodies.push(f);
                format!("{PREFIX}{}:{}", page.page_number, bodies.len())
            }));
        }
        rails.push((first + bodies.len(), supports));
        bodies.extend(group.rails);
    }
    publish(page, bodies, PREFIX)?;
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing sliding decisions")?;
    for d in &mut ds[first..] {
        d.reason = REASON;
    }
    for (i, ids) in rails {
        ds[i].support_wall_ids = ids.clone();
        ds[i + 1].support_wall_ids = ids;
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let failure = "sliding frame differs from certified stock and visible jambs";
    if !enabled
        && (page.pocket_stock.iter().any(|r| r.visible_rails)
            || page
                .short_pocket_cuts
                .iter()
                .any(|r| r.visible_rails || r.inset_heel)
            || page
                .placement_decisions
                .iter()
                .flatten()
                .any(|d| d.reason == REASON))
    {
        return Err(failure.into());
    }
    rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| derive(p).is_some_and(|v| !v.is_empty()),
        append,
        failure,
    )
}

pub(crate) fn pairs(page: &PageScan) -> Vec<PocketPair<'_>> {
    let Some(ds) = page.placement_decisions.as_ref() else {
        return vec![];
    };
    if ds.len() != page.walls.len() || !page.walls.iter().any(|w| w.id.starts_with(PREFIX)) {
        return vec![];
    }
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let doors: HashMap<_, _> = page
        .openings
        .iter()
        .filter(|o| eligible(o))
        .map(|o| (o.id.as_str(), o))
        .collect();
    ds.windows(2)
        .zip(page.walls.windows(2))
        .filter_map(|(ds, ws)| {
            let [stop, back] = ds[0].support_wall_ids.as_slice() else {
                return None;
            };
            let [id] = ds[0].opening_ids.as_slice() else {
                return None;
            };
            if !ws[0].id.starts_with(PREFIX)
                || ds[1].support_wall_ids != ds[0].support_wall_ids
                || ds[0].opening_ids != ds[1].opening_ids
            {
                return None;
            }
            Some(PocketPair {
                opening: *doors.get(id.as_str())?,
                stop: *walls.get(stop.as_str())?,
                rails: [&ws[0], &ws[1]],
                back: Some(*walls.get(back.as_str())?),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, u: f64, v: f64) -> Quad {
        [
            Point::new(x, y),
            Point::new(u, y),
            Point::new(u, v),
            Point::new(x, v),
        ]
    }

    fn sample() -> (Opening, Stock, Layer<'static>) {
        let (_, _, mut o) = crate::openings::physical_jambs::tests::fixture();
        o.kind = OpeningKind::Door;
        o.operation = "Sliding".into();
        o.evidence = OpeningEvidence::AuthoredPocketSlidingDoor;
        o.start = Point::new(0., 0.);
        o.end = Point::new(45., 0.);
        o.hinge = None;
        o.swing_observations.clear();
        let stock = Stock {
            rough: rect(0., -2.5, 45., 2.5),
            chase: rect(44.45, -1., 83., 1.),
            heel: rect(83., -2., 85., 2.),
            short: true,
        };
        let mut ink = Layer::default();
        ink.paint.push(("stop", rect(-20., -2., 0., 2.)));
        for (id, x, y, u, v) in [
            ("cap", 0., -2.5, 0., 2.5),
            ("south", -20., -2.5, 0., -2.5),
            ("north", -20., 2.5, 0., 2.5),
            ("outer a", 45., -2.5, 85., -2.5),
            ("outer b", 85., 2.5, 45., 2.5),
            ("inner a", 44.45, -1., 83., -1.),
            ("inner b", 83., 1., 44.45, 1.),
        ] {
            ink.lines.push(Line {
                id,
                a: Point::new(x, y),
                b: Point::new(u, v),
                outline_only: false,
            });
        }
        (o, stock, ink)
    }

    #[test]
    fn rails_keep_the_slot_and_white_cut_empty_under_reflection() {
        for reflect in [false, true] {
            let (mut o, mut stock, mut ink) = sample();
            if reflect {
                let swap = |p: Point| Point::new(p.y + 123., p.x + 17.);
                o.start = swap(o.start);
                o.end = swap(o.end);
                stock.rough = stock.rough.map(swap);
                stock.chase = stock.chase.map(swap);
                stock.heel = stock.heel.map(swap);
                ink.paint[0].1 = ink.paint[0].1.map(swap);
                for line in &mut ink.lines {
                    line.a = swap(line.a);
                    line.b = swap(line.b);
                }
            }
            let g = measure(&o, "u", stock, &ink, &[]).unwrap();
            assert_eq!(g.fresh().count(), 4);
            assert_eq!((g.rails[0].start + g.rails[1].start) * 0.5, o.end);
            for f in g.fresh() {
                assert!(!overlaps(f.body(), stock.rough, 1e-7));
                assert!(!overlaps(f.body(), stock.chase, 1e-7));
            }
            assert_eq!(g.rails[0].width, 1.);
            assert_eq!(g.back.start.distance(g.back.end), 2.);
        }
    }

    #[test]
    fn unpaired_or_competing_stock_and_unverified_rear_fail_closed() {
        for case in 0..6 {
            let (o, mut stock, mut ink) = sample();
            match case {
                0 => ink.lines.retain(|l| l.id != "inner b"),
                1 => ink.lines.retain(|l| l.id != "cap"),
                2 => ink.paint.clear(),
                3 => ink.paint.push(("duplicate", ink.paint[0].1)),
                4 => stock.short = false,
                _ => stock.heel = rect(82., -2., 85., 2.),
            }
            assert!(measure(&o, "u", stock, &ink, &[]).is_none(), "case {case}");
        }
    }

    // Start at the placement boundary with pre-certified native receipts.
    // Visibility, geometry parsing and signed hardware have their own tests.
    fn archived_pocket() -> PageScan {
        use crate::input::pocket_stock::{Receipt, RoughCut};
        use crate::openings::physical_jambs::tests::line;
        let mut page = super::super::tests::fixture();
        let (mut o, s, ink) = sample();
        o.host_wall_id.clear();
        o.host_wall_ids.clear();
        o.source_ids = vec!["u".into()];
        o.id = "signed slider".into();
        page.openings = vec![o];
        page.pocket_stock.push(Receipt {
            paint_source_id: "u".into(),
            visible_rails: true,
            pocket_source_id: "chase".into(),
            pocket_outline: s.chase,
            face_source_ids: ["outer a".into(), "outer b".into()],
            outline: rect(83., -2., 105., 2.),
            authored_faces: None,
        });
        page.pocket_door_cuts.push(RoughCut {
            pocket_paint_source_id: "u".into(),
            white_source_id: "cut".into(),
            outline: s.rough,
        });
        page.placement_paint_ids = Some(vec!["stop".into()]);
        page.primitives = ink
            .lines
            .into_iter()
            .map(|s| {
                let at = |p: Point| (if p.x == 85. { 105. } else { p.x }, p.y);
                line(s.id, at(s.a), at(s.b))
            })
            .collect();
        for (id, points) in [
            ("stop", ink.paint[0].1.to_vec()),
            (
                "u",
                [
                    (105., -2.),
                    (105., 2.),
                    (45., 2.),
                    (45., 1.),
                    (83., 1.),
                    (83., -1.),
                    (45., -1.),
                    (45., -2.),
                ]
                .map(|(x, y)| Point::new(x, y))
                .to_vec(),
            ),
        ] {
            let mut shape = line(id, (0., 0.), (0., 0.));
            shape.shape = Shape::Polyline {
                points,
                closed: true,
                filled: true,
            };
            page.primitives.push(shape);
        }
        page.walls.truncate(1);
        let w = &mut page.walls[0];
        w.start = Point::new(105., 0.);
        w.end = Point::new(83., 0.);
        w.thickness = 4.;
        w.source_ids = vec!["u".into()];
        w.body = BodyEvidence::FilledBody;
        let d = page.placement_decisions.as_mut().unwrap();
        d.truncate(1);
        d[0].reason = WallReason::SourceBoundedPocketStock;
        d[0].status = WallStatus::Ready;
        d[0].opening_ids.clear();
        page
    }

    #[test]
    fn sliding_replay_preserves_existing_reversed_back_and_rejects_lost_or_tampered_rails() {
        let mut page = archived_pocket();
        let before = serde_json::to_value(&page).unwrap();
        assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
        append(&mut page).unwrap();
        assert_eq!(page.walls.len(), 4);
        let paired = pairs(&page);
        assert_eq!(paired.len(), 1);
        assert_eq!(paired[0].back.unwrap(), &page.walls[0]);
        assert_eq!(
            paired[0].threshold(),
            [Point::new(0., 0.), Point::new(45., 0.)]
        );
        assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
        let mut replay = Cow::Borrowed(&page);
        rewind(&mut replay, true).unwrap();
        assert_eq!(before, serde_json::to_value(replay.as_ref()).unwrap());
        for case in 0..5 {
            let mut altered = page.clone();
            match case {
                0 => altered.walls[2].thickness += 0.1,
                1 => altered.pocket_stock[0].visible_rails = false,
                2 => altered.placement_decisions.as_mut().unwrap()[2]
                    .support_wall_ids
                    .reverse(),
                3 => altered.pocket_door_cuts[0].outline[0].x -= 0.2,
                _ => altered.semantics.routing.pop().map(|_| ()).unwrap(),
            }
            assert!(
                rewind(&mut Cow::Borrowed(&altered), true).is_err(),
                "case {case}"
            );
        }
    }

    #[test]
    fn invisible_rails_masked_stop_and_competing_doors_cannot_produce_ready_material() {
        for case in 0..4 {
            let mut page = archived_pocket();
            match case {
                0 => page.pocket_stock[0].visible_rails = false,
                1 => page.openings[0].id = "pocket-sliding:masked:1:1".into(),
                2 => page.placement_paint_ids.as_mut().unwrap().clear(),
                _ => {
                    let mut other = page.openings[0].clone();
                    other.kind = OpeningKind::Window;
                    other.id = "crossing".into();
                    other.start = Point::new(50., -4.);
                    other.end = Point::new(50., 4.);
                    page.openings.push(other);
                }
            }
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 1, "case {case}");
        }
    }
}
