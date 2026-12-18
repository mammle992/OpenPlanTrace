//! Extra review evidence for a certified double-line wall network only.
//! Faces still come from the final placement graph. Captions cannot close
//! a gap, create a portal or certify that an enclosed space is habitable.
use super::{BTreeSet, Face, Graph, HashSet, PageScan, Point, Shape, Value, inside, json};
use crate::model::{LayerKind, Primitive, on_segment};
use crate::placement::{WallReason, WallStatus};

mod scale;
pub(super) use scale::measure;
#[cfg(test)]
mod tests;

pub(super) struct Network<'a> {
    ready: HashSet<&'a str>,
    notes: Vec<&'a Primitive>,
}

#[derive(Default)]
pub(super) struct Ink<'a> {
    caption: Option<(&'a str, &'a str)>,
    printed: Option<(f64, &'a str)>,
}

impl Ink<'_> {
    pub(super) fn mark(self, room: &mut Value) {
        room["roomBasis"] = json!("PairedWallNetwork");
        // Keep weak evidence separate from the label and floor records
        // independently anchored to the source before placement.
        if room["label"].is_null()
            && let Some((text, id)) = self.caption
        {
            room["captionBasis"] = json!("UniqueInteriorCaption");
            room["sourceCaption"] = json!(text);
            room["sourceCaptionId"] = json!(id);
        }
        if room["printedAreaSquareMeters"].is_null()
            && let Some((area, id)) = self.printed
        {
            room["printedAreaSquareMeters"] = json!(area);
            room["areaSourceIds"] = json!([id]);
        }
    }
}

fn area(text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase();
    let n = ["m2", "m²", "m^2", "㎡"]
        .iter()
        .find_map(|s| text.strip_suffix(s))?
        .trim();
    if !n
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
    {
        return None;
    }
    let value = n.replace(',', ".").parse::<f64>().ok()?;
    (value.is_finite() && value > 0.).then_some(value)
}

type Check<T> = Result<T, &'static str>;

impl<'a> Network<'a> {
    pub(super) fn certified(page: &'a PageScan) -> Option<Self> {
        let decisions = page.placement_decisions.as_ref()?;
        if decisions.len() != page.walls.len() || decisions.len() < 3 {
            return None;
        }
        let mut ready = HashSet::new();
        for (d, w) in decisions.iter().zip(&page.walls) {
            if d.reason != WallReason::PairedWallNetwork
                || d.status != WallStatus::Ready
                || d.wall_id != w.id
                || d.placement_extent.is_some()
                || !ready.insert(w.id.as_str())
            {
                return None;
            }
        }
        let notes = page
            .primitives
            .iter()
            .filter(|p| {
                matches!(&p.shape, Shape::Text { value, .. } if value.len() <= 128)
                    && matches!(p.layer_kind(), LayerKind::Room | LayerKind::Annotation)
            })
            .collect();
        Some(Self { ready, notes })
    }

    fn ink(&self, poly: &[Point]) -> Check<Ink<'a>> {
        let mut found = Ink::default();
        let (mut largest, mut second) = (0_f64, 0_f64);
        for &p in &self.notes {
            let Shape::Text { at, value, height } = &p.shape else {
                continue;
            };
            if *height <= 0.
                || !height.is_finite()
                || !inside(*at, poly)
                || poly
                    .iter()
                    .zip(poly.iter().cycle().skip(1))
                    .any(|(&a, &b)| on_segment(*at, a, b).0.distance(*at) < 0.5 * height)
            {
                continue;
            }
            if let Some(m2) = area(value) {
                if found.printed.replace((m2, &p.id)).is_some() {
                    return Err("MultipleAreaAnnotations");
                }
            } else if crate::room_labels::plausible(value) && !value.chars().any(char::is_numeric) {
                if *height > largest {
                    second = largest;
                    largest = *height;
                    found.caption = Some((value, &p.id));
                } else {
                    second = second.max(*height);
                }
            }
        }
        // Two competing room-size captions may mean a missing partition.
        // Small equipment notes alone should not overrule a larger heading.
        if second > 0. && largest <= 1.2 * second {
            return Err("MultipleInteriorCaptions");
        }
        Ok(found)
    }

    pub(super) fn inspect(
        &self,
        tagged: bool,
        graph: &Graph,
        face: &Face,
        openings: &[Value],
        portals: &BTreeSet<&str>,
        doors: &HashSet<&str>,
        width: f64,
        work: &mut usize,
    ) -> Check<Ink<'a>> {
        // Do not promote a label-free equipment outline, narrow service
        // chase, nested object or wall-sized sliver to a room candidate.
        let poly = &face.polygon;
        if !face.simple
            || width <= 0.
            || !width.is_finite()
            || face.area < 25. * width * width
            || face.walk.len() < 4
        {
            return Err("PossibleVoid");
        }
        let checks = self.notes.len() * 2 + graph.edges.len() + openings.len() * 3;
        *work = work
            .checked_sub(poly.len().saturating_mul(checks))
            .ok_or("ReviewLimit")?;
        let mut solids = 0;
        let mut length = 0.;
        let mut perimeter = 0.;
        let mut used = HashSet::new();
        for &half in &face.walk {
            let index = half / 2;
            let e = &graph.edges[index].evidence;
            let span = graph.nodes[graph.start(half)].distance(graph.nodes[graph.start(half ^ 1)]);
            perimeter += span;
            used.insert(index);
            if e.solid
                && e.portals.is_empty()
                && e.walls.len() == 1
                && e.walls.iter().all(|id| self.ready.contains(id))
            {
                solids += 1;
                length += span;
            } else if e.portals.len() != 1 || e.solid {
                return Err("UnverifiedNetworkEdge");
            }
        }
        if solids < 3 || length < perimeter * 0.5 || face.area < width * perimeter {
            return Err("PossibleVoid");
        }
        // The planar face walker peels loose graph branches. A surviving
        // ring around one of these branches cannot stand for a single room.
        for (i, edge) in graph.edges.iter().enumerate() {
            if !used.contains(&i) {
                let [a, b] = edge.ends.map(|i| graph.nodes[i]);
                if inside((a + b) * 0.5, poly) {
                    return Err("InteriorNetworkBranch");
                }
            }
        }
        for o in openings {
            let id = o["id"].as_str().ok_or("UnverifiedNetworkEdge")?;
            if portals.contains(id) {
                continue;
            }
            let line = o
                .get("placementThreshold")
                .filter(|s| s.is_object())
                .unwrap_or(o);
            if let (Some(a), Some(b)) = (super::point(&line["start"]), super::point(&line["end"]))
                && [0.1, 0.5, 0.9]
                    .iter()
                    .all(|&t| inside(a + (b - a) * t, poly))
            {
                return Err("InteriorNetworkOpening");
            }
        }
        // A note inside a sealed shaft is not a room anchor. Require a
        // measured door on the ring or an independent floor annotation.
        if !tagged && !portals.iter().any(|id| doors.contains(id)) {
            return Err("PossibleVoid");
        }
        self.ink(poly)
    }
}
