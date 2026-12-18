//! Connect exact batt terminals through a separately measured opening.
use super::{
    Aperture, ConnectionKind, Link, OpeningEvidence, OpeningKind, PageScan, Point, Rect, Solid,
    WallReason, WallStatus, charge, crosses_aperture, ids,
};
use crate::input::{partition_batt_fragments::Receipt, raster::PdfRoute};
use crate::layers::{is_named_exterior_wall, named_exterior_wall};
use crate::model::{Primitive, Shape};
use crate::placement::exterior_piers::{corners, overlaps};
use crate::placement::insulation::MaterialTile;
use std::collections::{HashMap, HashSet};

pub(super) const EVIDENCE: &str = "authored_batt_rough_opening_threshold_no_material";
pub(super) const MASKED_SEAM: &str = "source_bounded_partition_batt_seam_no_material";
const MAX_WORK: usize = 500_000;

struct Stock<'a> {
    solid: usize,
    source_id: &'a str,
    layer: &'a str,
    validated_cap: Option<&'a [String]>,
    // Only the outer terminal is an authored jamb. The other end at the
    // paint mask is a seam, even if a stroke looks transverse there.
    partition: Option<(&'a Receipt, Point)>,
}

struct Jamb<'a> {
    at: Point,
    stock: &'a Stock<'a>,
    cap: Vec<&'a str>,
    inset: f64,
    measured_bar: bool,
}

fn suitable(aperture: &Aperture<'_>) -> bool {
    let o = aperture.opening;
    match o.kind {
        OpeningKind::Door => {
            matches!(
                o.evidence,
                OpeningEvidence::FiniteJambSwing
                    | OpeningEvidence::WallGapSwing
                    | OpeningEvidence::AuthoredExteriorSwingCasing
            ) && !o.swing_observations.is_empty()
        }
        OpeningKind::Window => matches!(
            o.evidence,
            OpeningEvidence::FiniteWindowAssembly
                | OpeningEvidence::AuthoredWindowFrame
                | OpeningEvidence::CompositeWindowFrame
        ),
    }
}

fn matches_tile(solid: &Solid, tile: &MaterialTile, eps: f64) -> bool {
    tile.repeat.unit().cross(solid.axis()).abs() <= 1e-6
        && matches_outline(solid, &tile.outline, eps)
}

pub(super) fn matches_outline(solid: &Solid, outline: &[Point; 4], eps: f64) -> bool {
    let axis = solid.axis();
    if solid.axis_offset.norm() > eps {
        return false;
    }
    let corner = |along: f64, across: f64| {
        outline.iter().any(|&p| {
            let local = p - solid.a;
            (local.dot(axis) - along).abs() <= eps && (axis.cross(local) - across).abs() <= eps
        })
    };
    [0., solid.length()]
        .into_iter()
        .all(|along| corner(along, solid.half) && corner(along, -solid.half))
}

pub(super) fn stroke(p: &Primitive) -> Option<[Point; 2]> {
    let Shape::Line { start, end } = p.shape else {
        return None;
    };
    (p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.) && !p.id.contains(":clip:"))
        .then_some([start, end])
}

pub(super) fn cap<'a>(
    lines: &[&'a Primitive],
    at: Point,
    axis: Point,
    half: f64,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let mut intervals: Vec<_> = lines
        .iter()
        .filter_map(|&p| {
            let [a, b] = stroke(p)?.map(|q| q - at);
            if a.dot(axis).abs().max(b.dot(axis).abs()) > eps {
                return None;
            }
            let [u, v] = [axis.cross(a), axis.cross(b)];
            let lo = u.min(v).max(-half);
            let hi = u.max(v).min(half);
            (hi - lo > eps).then_some((lo, hi, p.id.as_str()))
        })
        .collect();
    intervals.sort_unstable_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.cmp(b.2))
    });
    let mut end = -half;
    let mut chosen = Vec::new();
    for (lo, hi, source) in intervals {
        if lo > end + eps {
            break;
        }
        if hi > end + eps {
            chosen.push(source);
            end = hi;
            if end >= half - eps {
                return Some(chosen);
            }
        }
    }
    None
}

fn jamb<'a>(
    stock: &'a Stock<'a>,
    solid: &Solid,
    lines: &[&'a Primitive],
    opening_ink: &[&'a Primitive],
    at: Point,
    inward: Point,
    aperture_depth: f64,
    eps: f64,
    work: &mut usize,
) -> Result<Option<Jamb<'a>>, String> {
    let span = solid.b - solid.a;
    if span.cross(inward).abs() > eps {
        return Ok(None);
    }
    let terminal = if span.dot(inward) > 0. {
        solid.b
    } else {
        solid.a
    };
    if stock
        .partition
        .is_some_and(|(_, rough)| terminal.distance(rough) > eps)
    {
        return Ok(None);
    }
    let cross = (at - terminal).cross(inward).abs();
    let depth = (at - terminal).dot(inward);
    if cross > solid.half + aperture_depth + eps || depth < -eps || depth > solid.half + eps {
        return Ok(None);
    }
    // The published frame lane can sit outside the batt center. Require a
    // transverse observation from that opening at the jamb, within the finite
    // rebate from frame to stock, and with positive depth inside the batt.
    charge(work, opening_ink.len())?;
    let mut tied = false;
    let mut measured_bar = false;
    for ends in opening_ink.iter().filter_map(|p| stroke(p)) {
        let [a, b] = ends.map(|q| q - terminal);
        let ax = a.dot(inward);
        let bx = b.dot(inward);
        let [u, v] = [a.cross(inward), b.cross(inward)];
        if (ax - bx).abs() <= eps
            && ax >= -eps
            && ax <= depth + eps
            && u.max(v).min(solid.half) - u.min(v).max(-solid.half) > eps
        {
            tied = true;
            measured_bar |= (ax - depth).abs() <= eps;
        }
    }
    if !tied {
        return Ok(None);
    }
    let n = lines.len();
    charge(work, n.saturating_mul(n.max(1).ilog2() as usize + 1))?;
    let guarded;
    let lines = if let Some(ids) = stock.validated_cap {
        guarded = lines
            .iter()
            .copied()
            .filter(|p| ids.contains(&p.id))
            .collect::<Vec<_>>();
        guarded.as_slice()
    } else {
        lines
    };
    Ok(
        cap(lines, terminal, inward, solid.half, eps).map(|cap| Jamb {
            at: terminal,
            stock,
            cap,
            inset: depth,
            measured_bar,
        }),
    )
}

fn cuts_lane(lane: Rect, aperture: Rect, eps: f64) -> bool {
    if aperture.half > eps {
        return overlaps(
            corners(lane.a, lane.b, 2. * lane.half),
            corners(aperture.a, aperture.b, 2. * aperture.half),
            eps,
        );
    }
    lane.clip(aperture.a, aperture.b, 0.)
        .is_some_and(|(lo, hi)| (hi - lo) * aperture.a.distance(aperture.b) > eps)
}

fn partition_terminal(solid: &Solid, receipt: &Receipt, eps: f64) -> Option<Point> {
    if receipt.masks.is_empty()
        || receipt.tile.repeat.unit().cross(solid.axis()).abs() > 1e-6
        || !receipt
            .visible_fragments
            .iter()
            .any(|outline| matches_outline(solid, outline, eps))
    {
        return None;
    }
    let axis = solid.axis();
    let [lo, hi] = receipt
        .tile
        .outline
        .iter()
        .map(|&p| (p - solid.a).dot(axis))
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], x| {
            [lo.min(x), hi.max(x)]
        });
    match (lo.abs() <= eps, (hi - solid.length()).abs() <= eps) {
        (true, false) => Some(solid.a),
        (false, true) => Some(solid.b),
        _ => None,
    }
}

fn archived_apertures<'a>(page: &'a PageScan) -> Vec<(Aperture<'a>, &'a str)> {
    let widths = page
        .walls
        .iter()
        .map(|w| (w.id.as_str(), w.thickness * 0.5))
        .collect::<HashMap<_, _>>();
    page.window_panes
        .iter()
        .map(|p| {
            let o = &p.observation;
            let half = o
                .host_wall_ids
                .iter()
                .filter_map(|id| widths.get(id.as_str()).copied())
                .fold(0_f64, f64::max);
            (
                Aperture {
                    opening: o,
                    rect: Rect {
                        a: o.start,
                        b: o.end,
                        half,
                    },
                    framed_door: None,
                },
                p.frame_opening_id.as_str(),
            )
        })
        .collect()
}

fn masked_seams(
    page: &PageScan,
    stocks: &[Stock<'_>],
    solids: &[Solid],
    apertures: &[Aperture<'_>],
    panes: &[(Aperture<'_>, &str)],
    eps: f64,
    work: &mut usize,
) -> Result<Vec<Link>, String> {
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for stock in stocks {
        if let Some((receipt, rough)) = stock.partition {
            let solid = &solids[stock.solid];
            let masked = if solid.a.distance(rough) <= eps {
                solid.b
            } else {
                solid.a
            };
            groups
                .entry(stock.source_id)
                .or_default()
                .push((stock.solid, masked, rough, receipt));
        }
    }
    let mut links = Vec::new();
    for group in groups.values() {
        let [(a, start, rough_a, receipt), (b, end, rough_b, _)] = group.as_slice() else {
            continue;
        };
        let solid = &solids[*a];
        let span = *end - *start;
        let width = solid.half * 2.;
        let axis = solid.axis();
        if solid.wall == solids[*b].wall
            || (*start - *rough_a).dot(span) <= 0.
            || (*rough_b - *end).dot(span) <= 0.
            || span.cross(axis).abs() > eps
            || (*rough_b - *end).cross(axis).abs() > eps
            || (solid.half - solids[*b].half).abs() > eps
            || span.norm() <= eps
            || span.norm() > width + eps
        {
            continue;
        }
        let lane = Rect {
            a: *start,
            b: *end,
            half: solid.half,
        };
        // A gap under an explicit transverse material mask is topology only.
        // A finite observed aperture overlapping the stock vetoes the seam.
        charge(work, apertures.len().saturating_add(panes.len()))?;
        if apertures
            .iter()
            .chain(panes.iter().map(|(pane, _)| pane))
            .any(|aperture| cuts_lane(lane, aperture.rect, eps))
        {
            continue;
        }
        links.push(Link {
            a: *start,
            b: *end,
            kind: ConnectionKind::MaskedStockContact,
            wall_ids: ids([
                page.walls[solid.wall].id.clone(),
                page.walls[solids[*b].wall].id.clone(),
            ]),
            opening_ids: vec![],
            source_ids: ids(std::iter::once(receipt.tile.id.clone())
                .chain(receipt.masks.iter().map(|mask| mask.source_id.clone()))),
            evidence: MASKED_SEAM,
            anchors: [Some(*a), Some(*b)],
        });
    }
    Ok(links)
}

fn candidates(
    page: &PageScan,
    solids: &[Solid],
    apertures: &[Aperture],
    links: &[Link],
    eps: f64,
    work: &mut usize,
    allow_partition_stock: bool,
) -> Result<Vec<Link>, String> {
    charge(
        work,
        page.material_tiles.len().saturating_add(page.walls.len()),
    )?;
    let tiles: HashMap<_, _> = page
        .material_tiles
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let mut partitions = HashMap::new();
    if allow_partition_stock
        && page
            .pdf_input
            .as_ref()
            .is_some_and(|pdf| matches!(pdf.route, PdfRoute::Vector | PdfRoute::Mixed))
    {
        charge(work, page.partition_batt_fragments.len())?;
        partitions.extend(
            page.partition_batt_fragments
                .iter()
                .map(|r| (r.tile.id.as_str(), r)),
        );
    }
    let decisions: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| {
            d.status == WallStatus::Ready && d.reason == WallReason::SourceBoundedExteriorCore
        })
        .map(|d| (d.wall_id.as_str(), d))
        .collect();
    let mut stocks = Vec::new();
    for (i, solid) in solids.iter().enumerate() {
        charge(work, 1)?;
        let w = &page.walls[solid.wall];
        let Some(d) = decisions.get(w.id.as_str()) else {
            continue;
        };
        charge(work, d.support_source_ids.len())?;
        if super::super::exterior_cores::is_white_stock(w) {
            charge(work, page.exterior_white_stock.len())?;
            if let Some(receipt) = page.exterior_white_stock.iter().find(|r| {
                r.batt_corner.is_some()
                    && d.support_source_ids.contains(&r.paint_source_id)
                    && r.body() == Some(([w.start, w.end], w.thickness))
                    && solid.axis_offset.norm() <= eps
                    && solid.a.distance(w.start).max(solid.b.distance(w.end)) <= eps
            }) {
                stocks.push(Stock {
                    solid: i,
                    source_id: &receipt.paint_source_id,
                    layer: &receipt.layer,
                    validated_cap: Some(&receipt.facing_source_ids[2..]),
                    partition: None,
                });
            }
            continue;
        }
        if !super::super::exterior_cores::is_finite_batt(w) {
            continue;
        }
        let whole = d
            .support_source_ids
            .iter()
            .filter_map(|id| tiles.get(id.as_str()))
            .filter_map(|&t| Some((t, t.layer.as_deref()?)))
            .filter(|(t, s)| is_named_exterior_wall(s) && matches_tile(solid, t, eps))
            .map(|(tile, layer)| Stock {
                solid: i,
                source_id: &tile.id,
                layer,
                validated_cap: None,
                partition: None,
            });
        let split = d
            .support_source_ids
            .iter()
            .filter_map(|id| partitions.get(id.as_str()).copied())
            .filter_map(|receipt| {
                let layer = receipt
                    .tile
                    .layer
                    .as_deref()
                    .filter(|s| is_named_exterior_wall(s))?;
                let outer = partition_terminal(solid, receipt, eps)?;
                receipt
                    .masks
                    .iter()
                    .all(|m| d.support_source_ids.contains(&m.source_id))
                    .then_some(Stock {
                        solid: i,
                        source_id: &receipt.tile.id,
                        layer,
                        validated_cap: Some(&d.support_source_ids),
                        partition: Some((receipt, outer)),
                    })
            });
        let mut candidates = whole.chain(split);
        if let Some(stock) = candidates.next()
            && candidates.next().is_none()
        {
            stocks.push(stock);
        }
    }
    if stocks.len() < 2 {
        return Ok(vec![]);
    }
    charge(work, page.primitives.len().saturating_add(links.len()))?;
    let mut lines: HashMap<&str, Vec<&Primitive>> = HashMap::new();
    let native: HashMap<_, _> = page
        .primitives
        .iter()
        .filter_map(|p| {
            let layer = named_exterior_wall(p)?;
            stroke(p)?;
            lines.entry(layer).or_default().push(p);
            Some((p.id.as_str(), (p, layer)))
        })
        .collect();
    let resolved: HashSet<_> = links
        .iter()
        .filter(|l| {
            matches!(
                l.kind,
                ConnectionKind::DoorThreshold | ConnectionKind::WindowThreshold
            )
        })
        .flat_map(|l| l.opening_ids.iter().map(String::as_str))
        .collect();
    let panes = if partitions.is_empty() {
        vec![]
    } else {
        charge(
            work,
            page.walls.len().saturating_add(page.window_panes.len()),
        )?;
        archived_apertures(page)
    };
    let mut proposals = Vec::new();
    for aperture in apertures {
        let o = aperture.opening;
        if !suitable(aperture) || resolved.contains(o.id.as_str()) {
            continue;
        }
        charge(work, o.source_ids.len().saturating_add(stocks.len()))?;
        let mut ink: HashMap<&str, Vec<&Primitive>> = HashMap::new();
        for (p, layer) in o.source_ids.iter().filter_map(|id| native.get(id.as_str())) {
            ink.entry(*layer).or_default().push(*p);
        }
        let [start, end] = [aperture.rect.a, aperture.rect.b];
        let axis = (end - start).unit();
        let mut ends = [Vec::new(), Vec::new()];
        for stock in &stocks {
            let Some(opening_ink) = ink.get(stock.layer) else {
                continue;
            };
            let stock_lines = &lines[stock.layer];
            let solid = &solids[stock.solid];
            for (side, point, inward) in [(0, start, axis), (1, end, axis * -1.)] {
                if let Some(jamb) = jamb(
                    stock,
                    solid,
                    stock_lines,
                    opening_ink,
                    point,
                    inward,
                    aperture.rect.half,
                    eps,
                    work,
                )? {
                    ends[side].push(jamb);
                }
            }
        }
        let ([a], [b]) = (ends[0].as_slice(), ends[1].as_slice()) else {
            continue;
        };
        let [ai, bi] = [a.stock.solid, b.stock.solid];
        let [left, right] = [&solids[ai], &solids[bi]];
        if left.wall == right.wall
            || a.stock.layer != b.stock.layer
            || a.stock.source_id == b.stock.source_id
            || (left.half - right.half).abs() > eps
            || (b.at - a.at).cross(axis).abs() > eps
            || (b.at - a.at).dot(axis) <= eps
        {
            continue;
        }
        let split_stock = a.stock.partition.is_some() || b.stock.partition.is_some();
        // For masked stock require a transverse bar at each observed window
        // end and near-equal rebates. Separate authored frame and stock draws
        // can round that difference by a small fraction of the stock depth.
        if split_stock
            && (o.kind != OpeningKind::Window
                || !a.measured_bar
                || !b.measured_bar
                || (a.inset - b.inset).abs() > eps.max(left.half * 0.001))
        {
            continue;
        }
        let rough = corners(a.at, b.at, left.half * 2.);
        // A ready body or another aperture across the same cut defeats the
        // threshold. Mere contact at its two cap planes is allowed.
        charge(work, solids.len().saturating_add(apertures.len()))?;
        if solids.iter().enumerate().any(|(i, solid)| {
            let s = solid.rect();
            i != ai && i != bi && overlaps(rough, corners(s.a, s.b, s.half * 2.), eps)
        }) || apertures.iter().any(|other| {
            let s = other.rect;
            o.id != other.opening.id
                && s.half > eps
                && overlaps(rough, corners(s.a, s.b, s.half * 2.), eps)
        }) || crosses_aperture(a.at, b.at, apertures, Some(&o.id), eps, work)?
            || crosses_aperture(start, end, apertures, Some(&o.id), eps, work)?
        {
            continue;
        }
        if split_stock {
            charge(work, panes.len())?;
            let lane = Rect {
                a: a.at,
                b: b.at,
                half: left.half,
            };
            if panes
                .iter()
                .any(|(other, owner)| *owner != o.id.as_str() && cuts_lane(lane, other.rect, eps))
            {
                continue;
            }
        }
        proposals.push(Link {
            a: a.at,
            b: b.at,
            kind: match o.kind {
                OpeningKind::Door => ConnectionKind::DoorThreshold,
                OpeningKind::Window => ConnectionKind::WindowThreshold,
            },
            wall_ids: ids([
                page.walls[left.wall].id.clone(),
                page.walls[right.wall].id.clone(),
            ]),
            opening_ids: vec![o.id.clone()],
            source_ids: ids(o
                .source_ids
                .iter()
                .cloned()
                .chain(a.cap.iter().chain(&b.cap).map(|s| (*s).to_owned()))),
            evidence: EVIDENCE,
            anchors: [Some(ai), Some(bi)],
        });
    }
    // A rough cap may serve only one independently measured opening.
    let mut incidence = HashMap::new();
    for link in &proposals {
        for (point, solid) in [(link.a, link.anchors[0]), (link.b, link.anchors[1])] {
            *incidence
                .entry((super::point_key(point), solid))
                .or_insert(0) += 1;
        }
    }
    proposals.retain(|l| {
        incidence[&(super::point_key(l.a), l.anchors[0])] == 1
            && incidence[&(super::point_key(l.b), l.anchors[1])] == 1
    });
    if !partitions.is_empty() {
        proposals.extend(masked_seams(
            page, &stocks, solids, apertures, &panes, eps, work,
        )?);
    }
    Ok(proposals)
}

pub(super) fn append(
    page: &PageScan,
    solids: &[Solid],
    apertures: &[Aperture],
    links: &mut Vec<Link>,
    eps: f64,
    work: &mut usize,
    allow_partition_stock: bool,
) -> bool {
    if (page.material_tiles.is_empty() || !apertures.iter().any(suitable))
        && !(allow_partition_stock && !page.partition_batt_fragments.is_empty())
    {
        return true;
    }
    let budget = (*work / 4).min(MAX_WORK);
    let mut remaining = budget;
    let proposed = candidates(
        page,
        solids,
        apertures,
        links,
        eps,
        &mut remaining,
        allow_partition_stock,
    );
    *work -= budget - remaining;
    let Ok(proposed) = proposed else { return false };
    if links.len().saturating_add(proposed.len()) > super::MAX_EDGES {
        return false;
    }
    links.extend(proposed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::partition_batt_fragments::PartitionMask;

    #[test]
    fn inset_opening_needs_contiguous_native_cap_at_the_exact_batt_end() {
        let p = Point::new;
        let layer = "231 Exterior Walls";
        let tile = MaterialTile {
            id: "batt".into(),
            layer: Some(layer.into()),
            outline: [p(0., -2.), p(10., -2.), p(10., 2.), p(0., 2.)],
            origin: p(0., -2.),
            repeat: p(2., 0.),
            across: p(0., 4.),
            strokes: vec![],
        };
        let stock = Stock {
            solid: 0,
            source_id: "batt",
            layer,
            validated_cap: None,
            partition: None,
        };
        let solid = Solid {
            a: p(0., 0.),
            b: p(10., 0.),
            axis_offset: p(0., 0.),
            half: 2.,
            wall: 0,
            cuts: vec![0., 1.],
        };
        let line = |id: &str, a: Point, b: Point| Primitive {
            id: id.into(),
            layer: Some(layer.into()),
            layer_category_override: None,
            stroke_width: Some(0.2),
            shape: Shape::Line { start: a, end: b },
        };
        let lower = line("lower", p(10., -2.), p(10., 0.));
        let upper = line("upper", p(10., 0.), p(10., 2.));
        let disconnected = line("gap", p(10., 0.01), p(10., 2.));
        let displaced = line("displaced", p(10.01, 0.), p(10.01, 2.));
        let measure = |lines: &[&Primitive], ink: &[&Primitive]| {
            jamb(
                &stock,
                &solid,
                lines,
                ink,
                p(11., 3.),
                p(1., 0.),
                1.,
                1e-8,
                &mut MAX_WORK.clone(),
            )
            .unwrap()
            .map(|j| {
                (
                    j.at,
                    j.cap.into_iter().map(str::to_owned).collect::<Vec<_>>(),
                )
            })
        };
        assert!(matches_tile(&solid, &tile, 1e-8));
        assert_eq!(
            measure(&[&lower, &upper], &[&upper]),
            Some((p(10., 0.), vec!["lower".to_owned(), "upper".to_owned()]))
        );
        assert!(measure(&[&lower, &upper], &[]).is_none());
        assert!(measure(&[&lower, &disconnected], &[&lower]).is_none());
        assert!(measure(&[&lower, &displaced], &[&lower]).is_none());
    }

    #[test]
    fn a_partition_fragment_can_only_offer_its_bounded_outer_terminal() {
        let p = Point::new;
        let outline = |a, b| [p(a, -2.), p(b, -2.), p(b, 2.), p(a, 2.)];
        let layer = "231 Exterior Walls";
        let receipt = Receipt {
            tile: MaterialTile {
                id: "masked-batt".into(),
                layer: Some(layer.into()),
                outline: outline(0., 10.),
                origin: p(0., -2.),
                repeat: p(4., 0.),
                across: p(0., 4.),
                strokes: vec![],
            },
            partition_layer: "241 Interior Walls".into(),
            masks: vec![PartitionMask {
                source_id: "partition".into(),
                outline: [p(3., -20.), p(7., -20.), p(7., 2.), p(3., 2.)],
            }],
            visible_fragments: [outline(0., 3.), outline(7., 10.)],
        };
        let solid = Solid {
            a: p(7., 0.),
            b: p(10., 0.),
            axis_offset: p(0., 0.),
            half: 2.,
            wall: 0,
            cuts: vec![0., 1.],
        };
        let exact = partition_terminal(&solid, &receipt, 1e-8);
        assert_eq!(exact, Some(p(10., 0.)));
        assert!(
            partition_terminal(
                &Solid {
                    a: p(7.01, 0.),
                    ..solid.clone()
                },
                &receipt,
                1e-8
            )
            .is_none()
        );
        let stock = Stock {
            solid: 0,
            source_id: &receipt.tile.id,
            layer,
            validated_cap: None,
            partition: exact.map(|rough| (&receipt, rough)),
        };
        let measure = |at, inward| {
            let cap = Primitive {
                id: "transverse".into(),
                layer: Some(layer.into()),
                layer_category_override: None,
                stroke_width: Some(0.2),
                shape: Shape::Line {
                    start: at + p(0., -2.),
                    end: at + p(0., 2.),
                },
            };
            jamb(
                &stock,
                &solid,
                &[&cap],
                &[&cap],
                at,
                inward,
                1.,
                1e-8,
                &mut MAX_WORK.clone(),
            )
            .unwrap()
            .is_some()
        };
        assert!(measure(p(10., 0.), p(1., 0.)));
        assert!(!measure(p(7., 0.), p(-1., 0.)));
    }

    #[test]
    fn an_archived_aperture_inside_the_stock_width_vetoes_a_masked_seam() {
        let p = Point::new;
        let seam = Rect {
            a: p(3., 0.),
            b: p(7., 0.),
            half: 2.,
        };
        let pane = Rect {
            a: p(4., 1.5),
            b: p(6., 1.5),
            half: 0.,
        };
        assert!(cuts_lane(seam, pane, 1e-8));
        assert!(!cuts_lane(
            seam,
            Rect {
                a: p(3., 1.5),
                b: p(1., 1.5),
                ..pane
            },
            1e-8
        ));
        assert!(!cuts_lane(
            seam,
            Rect {
                a: p(4., 2.5),
                b: p(6., 2.5),
                ..pane
            },
            1e-8
        ));
    }
}
