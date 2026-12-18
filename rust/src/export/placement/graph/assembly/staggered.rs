//! A transverse insulation course sometimes continues to the far face of
//! a staggered T. The face returns and the pattern must each span the gap.
//! Nothing here changes the filled extent of a placement barrier.
use super::{
    Arm, Contact, LayerKind, PageScan, Point, Shape, Wall, intersects_aperture, wall_layers,
};

fn tile_edge(arm: Arm, center: Point, eps: f64) -> bool {
    let offset = Point::new(-arm.outward.y, arm.outward.x) * (arm.width * 0.5);
    [center + offset, center - offset]
        .into_iter()
        .all(|target| arm.tile.outline.iter().any(|p| p.distance(target) <= eps))
}

pub(super) fn contact<'a>(
    page: &'a PageScan,
    arms: &[Arm<'a>],
    stem: Arm<'a>,
    openings: &[[Point; 2]],
    work: &mut usize,
) -> Option<[Contact<'a>; 3]> {
    let eps = stem.width * 3e-5;
    let half = stem.width * 0.5;
    if !tile_edge(stem, stem.tip, eps) {
        return None;
    }
    let center = stem.tip + stem.outward * half;
    let mut sides = [None, None];
    for &arm in arms {
        if arm.tile.layer != stem.tile.layer
            || arm.outward.dot(stem.outward).abs() > 1e-6
            || (arm.width - stem.width).abs() > eps
        {
            continue;
        }
        let delta = center - arm.tip;
        let extra = delta.dot(arm.outward) - half;
        if delta.cross(arm.outward).abs() > eps || !(-eps..=0.3 * half).contains(&extra) {
            continue;
        }
        if sides[usize::from(extra > eps)].replace(arm).is_some() {
            return None;
        }
    }
    let [Some(flush), Some(setback)] = sides else {
        return None;
    };
    let seat = center - setback.outward * half;
    if flush.outward.dot(setback.outward) > -1. + 1e-6
        || !tile_edge(setback, seat, eps)
        || flush.wall.id == setback.wall.id
        || flush.tile.id == setback.tile.id
    {
        return None;
    }
    *work = work.checked_sub(
        page.primitives
            .len()
            .checked_mul(2)?
            .checked_add(openings.len())?,
    )?;
    if intersects_aperture(
        openings,
        center,
        stem.outward,
        setback.outward,
        half + eps,
        center.distance(setback.tip) + eps,
    ) {
        return None;
    }
    let offset = stem.outward * half;
    let far = center + offset;
    let targets = [
        // Far face of the continuing course.
        [flush.tip + offset, seat + offset],
        // Finish return and long far face of the staggered wall.
        [setback.tip - offset, seat - offset],
        [
            seat + offset,
            if setback.tip == setback.wall.start {
                setback.wall.end
            } else {
                setback.wall.start
            } + offset,
        ],
    ];
    let mut rails = [None; 3];
    for p in &page.primitives {
        if p.layer != stem.tile.layer
            || !p.stroke_width.is_some_and(|w| w > 0.)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        for (i, [a, b]) in targets.iter().enumerate() {
            if (start.distance(*a) <= eps && end.distance(*b) <= eps)
                || (end.distance(*a) <= eps && start.distance(*b) <= eps)
            {
                rails[i] = Some(p.id.as_str());
            }
        }
    }
    let [Some(a), Some(b), Some(c)] = rails else {
        return None;
    };
    let gap = Wall {
        start: stem.tip,
        end: far,
        ..stem.wall.clone()
    };
    let mut sources = wall_layers::single_partition_batt(page, &gap, stem.tile)?;
    let tips = [stem, flush, setback];
    sources.extend([a, b, c]);
    sources.extend(tips.map(|arm| arm.tile.id.as_str()));
    sources.sort_unstable();
    sources.dedup();
    Some([0, 1, 2].map(|i| Contact {
        ends: [tips[i].tip, center],
        walls: [0, 1, 2].map(|k| tips[(i + k) % 3].wall.id.as_str()),
        sources: sources.clone(),
    }))
}

#[test]
fn staggered_t_requires_complete_insulation_and_returns_and_keeps_the_jamb_clear() {
    use super::{contacts, tests::fixture};
    use std::collections::HashSet;
    let mut page = fixture();
    let p = Point::new;
    let ready = HashSet::from(["w", "e", "s"]);
    // The horizontal batt continues past its visible end at x=40. The
    // perpendicular below it starts one unit behind its authored tile.
    page.walls[1].start = p(45., 30.);
    page.walls[1].end = p(45., 60.);
    let tile = &mut page.material_tiles[1];
    tile.repeat = p(0., 10.);
    tile.across = p(-10., 0.);
    tile.outline = [p(40., 30.), p(50., 30.), p(50., 60.), p(40., 60.)];
    let tile = &mut page.material_tiles[2];
    tile.outline = [p(40., 0.), p(50., 0.), p(50., 20.), p(40., 20.)];
    for (line, [start, end]) in page.primitives.iter_mut().zip([
        [p(50., 30.), p(50., 20.)],
        [p(40., 19.), p(40., 20.)],
        [p(50., 20.), p(50., 0.)],
    ]) {
        line.shape = Shape::Line { start, end };
    }
    let proof = contacts(&page, &ready);
    assert_eq!(proof.len(), 1);
    assert!(proof[0].iter().all(|c| c.ends[1] == p(45., 25.)));
    for i in 0..page.primitives.len() {
        let mut broken = page.clone();
        broken.primitives.remove(i);
        assert!(contacts(&broken, &ready).is_empty());
    }
    page.openings.push(
        serde_json::from_value(serde_json::json!({
            "id":"opening","page":1,"kind":"Door","operation":"Hinged","hostWallId":"w",
            "hostWallIds":["w","e"],"start":p(40.,19.5),"end":p(50.,19.5),"hinge":null,
            "sourceIds":[],"evidence":"WallGapSwing","requiresReview":true
        }))
        .unwrap(),
    );
    assert!(contacts(&page, &ready).is_empty());
}
