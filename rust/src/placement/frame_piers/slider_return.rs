//! Short solid between a sliding-door cap and a pair of wall turns.
//! The opposite side must already be material. Stop at the nearest
//! transverse face, even when adjacent stud pens reach further.
use super::super::masked_junction_stock::Obstacle;
use super::*;
use crate::model::{Opening, OpeningKind};

fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

fn return_at(o: &Opening, rails: &[Rail<'_>], observed: &[Obstacle<'_>], i: usize) -> Option<Row> {
    let [anchor, other] = if i == 0 {
        [o.start, o.end]
    } else {
        [o.end, o.start]
    };
    let v = anchor.x == other.x;
    let [a, b] = [anchor, other].map(|z| orient(z, v));
    if a.y != b.y || a.x == b.x {
        return None;
    }
    let left = a.x > b.x;
    let cap = unique(
        rails
            .iter()
            .copied()
            .filter(|r| !r.stud && r.id == o.source_ids[i] && r.vertical != v),
    )?;
    let t = cap.b.x - cap.a.x;
    let e = t * 1e-6;
    if !cap.visible(t)
        || (cap.a.y - a.x).abs().max((cap.b.y - a.x).abs()) > e
        || ((cap.b.x + cap.a.x) * 0.5 - a.y).abs() > e
        || !(4.0..=15.).contains(&(a.distance(b) / t))
    {
        return None;
    }
    unique(observed.iter().filter(|ob| {
        if ob.host.is_none() {
            return false;
        }
        let [q, r, s, u] = ob.outline;
        let start = orient((q + u) * 0.5, v);
        let end = orient((r + s) * 0.5, v);
        (q.distance(u) - t).abs() <= e
            && start.distance(b).min(end.distance(b)) <= e
            && (start.y - end.y).abs() <= e
            && if left {
                start.x.max(end.x) <= b.x + e
            } else {
                start.x.min(end.x) >= b.x - e
            }
    }))?;
    let stud = unique(rails.iter().copied().filter(|r| {
        r.stud
            && r.id == o.source_ids[i + 2]
            && r.vertical != v
            && r.group == cap.group
            && r.visible(t)
            && (r.a.y - a.x).abs().max((r.b.y - a.x).abs()) <= e
    }))?;
    let mut sides = vec![];
    let mut turns = vec![];
    for bar in [cap, stud] {
        for low in [true, false] {
            let p = orient(bar.end(low), true);
            let side = unique(rails.iter().copied().filter(|r| {
                r.stud == bar.stud
                    && r.vertical == v
                    && r.group == bar.group
                    && r.visible(t)
                    && r.end(left).distance(p) <= e
                    && (r.a.y - r.b.y).abs() <= e
                    && (0.6..=1.75).contains(&((r.b.x - r.a.x) / t))
            }))?;
            let turn = unique(rails.iter().copied().filter(|r| {
                r.stud == bar.stud
                    && r.vertical != v
                    && r.group == bar.group
                    && orient(r.end(!low), true).distance(side.end(!left)) <= e
                    && (r.a.y - r.b.y).abs() <= e
                    && r.b.x - r.a.x >= 0.30 * t
            }))?;
            sides.push(side);
            turns.push(turn.id.to_owned());
        }
    }
    let lo = sides[0].a.x.max(sides[1].a.x);
    let hi = sides[0].b.x.min(sides[1].b.x);
    let pos = |x| orient(Point::new(x, a.y), v);
    let host = Wall {
        id: String::new(),
        page: o.page,
        start: pos(lo),
        end: pos(hi),
        thickness: t,
        body: BodyEvidence::ParallelFaces,
        source_ids: vec![sides[0].id.into(), sides[1].id.into()],
        curve: None,
        requires_review: true,
    };
    let mut run = Run {
        l: lo,
        r: hi,
        y: a.y,
        t,
        vertical: v,
        ends: [None, None],
    };
    run.ends[usize::from(!left)] = Some(Jamb {
        x: a.x,
        stud: stud.id,
        casing: cap.id,
        both_casings_visible: false,
        depth: 0.,
    });
    let (wall, mut proof) = run.propose(&host, rails)?;
    if wall.start.distance(host.start) > e
        || wall.end.distance(host.end) > e
        || !sides
            .iter()
            .all(|q| wall.source_ids.iter().any(|s| s == q.id))
    {
        return None;
    }
    proof.extend(turns);
    proof.sort_unstable();
    proof.dedup();
    (proof.len() == 6).then_some((wall, proof))
}

pub(super) fn extend(
    page: &PageScan,
    rails: &[Rail<'_>],
    protected: &[Guard<'_>],
    observed: &[Obstacle<'_>],
    accepted: &mut Vec<Row>,
) {
    let mut budget = LIMIT;
    for door in &page.openings {
        if door.evidence != OpeningEvidence::CappedBypassDoor
            || door.kind != OpeningKind::Door
            || door.source_ids.len() != 6
            || !door.swing_observations.is_empty()
        {
            continue;
        }
        for i in 0..2 {
            let Some(rem) = budget.checked_sub(
                rails.len() * 24 + observed.len() * 2 + protected.len() + accepted.len(),
            ) else {
                return;
            };
            budget = rem;
            let Some((mut w, proof)) = return_at(door, rails, observed, i) else {
                continue;
            };
            let outline = corners(w.start, w.end, w.thickness);
            let hit = |b| overlaps(outline, b, 1e-8) || beside_ready_wall(&w, b);
            if protected
                .iter()
                .any(|&(bounds, _)| obstructs(&w, bounds, false))
                || observed.iter().any(|v| hit(v.outline))
                || accepted
                    .iter()
                    .any(|(v, _)| hit(corners(v.start, v.end, v.thickness)))
            {
                continue;
            }
            w.id = format!("{PREFIX}{}:{}", page.page_number, accepted.len() + 1);
            accepted.push((w, proof));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_slider_return_needs_all_four_turns_and_the_opposite_wall() {
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(-60., 5.);
        door.end = Point::new(0., 5.);
        door.source_ids = ["a", "wall", "b", "stud", "c", "d"]
            .map(String::from)
            .to_vec();
        let mut rails = vec![];
        let mut line = |id: &'static str, stud: bool, vertical: bool, x, y, z, u| {
            rails.push(Rail {
                id,
                group: "walls",
                stud,
                vertical,
                pen: Some(if stud { 0.24 } else { 1.08 }),
                a: Point::new(x, y),
                b: Point::new(z, u),
            });
        };
        line("wall", false, true, 0., 0., 10., 0.);
        line("stud", true, true, 1., 0., 8.5, 0.);
        line("w1", false, false, 0., 0., 9., 0.);
        line("w2", false, false, 0., 10., 7., 10.);
        line("s1", true, false, 0., 1., 10., 1.);
        line("s2", true, false, 0., 8.5, 8.5, 8.5);
        line("turn1", false, true, -10., 9., 0., 9.);
        line("turn2", false, true, 10., 7., 20., 7.);
        line("turn3", true, true, -10., 10., 1., 10.);
        line("turn4", true, true, 8.5, 8.5, 20., 8.5);
        let observed = [Obstacle {
            host: Some("peer"),
            outline: corners(Point::new(-90., 5.), door.start, 10.),
        }];
        let (wall, proof) = return_at(&door, &rails, &observed, 1).unwrap();
        assert_eq!(wall.start, door.end);
        assert_eq!(wall.end, Point::new(7., 5.));
        assert_eq!(proof.len(), 6);
        assert!(return_at(&door, &rails, &[], 1).is_none());
        rails.pop();
        assert!(return_at(&door, &rails, &observed, 1).is_none());
    }
}
