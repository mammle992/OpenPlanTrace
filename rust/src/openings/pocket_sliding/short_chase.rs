//! Review-only pocket doors anchored by a short, visible cassette and signed hardware.
use super::*;
use crate::{
    input::{pocket_stock::short_chase as input, raster::PdfRoute},
    openings::short_swing::Signs,
};

const PREFIX: &str = "short-chase-sliding:";
const FAILURE: &str = "short-chase pocket door failed native source replay";

fn image_footprints(page: &PageScan) -> Option<Vec<[Point; 4]>> {
    let pdf = page.pdf_input.as_ref()?;
    let mut remaining: HashSet<_> = pdf.source_image_ids.iter().map(String::as_str).collect();
    if remaining.len() != pdf.source_image_ids.len() {
        return None;
    }
    let mut image = Vec::new();
    for p in &page.primitives {
        let Shape::Image { min, max } = p.shape else {
            continue;
        };
        if !remaining.remove(p.id.as_str())
            || !min.finite()
            || !max.finite()
            || min.x >= max.x
            || min.y >= max.y
        {
            return None;
        }
        image.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]);
    }
    (remaining.is_empty() && (pdf.route != PdfRoute::Mixed || !image.is_empty())).then_some(image)
}

fn witness(
    page: &PageScan,
    receipt: &input::Receipt,
    proof: &input::Geometry<'_>,
    by_id: &HashMap<&str, &Primitive>,
    signs: &Signs<'_>,
    work: &mut usize,
) -> Option<(Point, Point, Vec<String>)> {
    let f = Frame::of(proof.heel)?;
    let [rough, outside] = f.rect(receipt.rough)?;
    let [[heel, cassette_end], cassette] = f.rect(receipt.chase)?;
    let [mouth, stop] = rough;
    let lip = cassette_end - mouth;
    let width = f.width;
    if !f.eq(heel, 0.)
        || !(0.04 * width..=0.35 * width).contains(&lip)
        || !(0.25 * width..=0.75 * width).contains(&(cassette[1] - cassette[0]))
    {
        return None;
    }
    let mid = cassette[0].midpoint(cassette[1]);
    let start = f.world(stop, mid);
    let end = f.world(mouth, mid);
    let sign = signs.at(proof.source, start, end)?;
    if !sign.iter().all(|id| id.starts_with("pdf:")) {
        return None;
    }
    let ink = receipt
        .ink_source_ids
        .iter()
        .map(|id| {
            let p = by_id.get(id.as_str())?;
            Some(Ink {
                id,
                width: p.stroke_width?,
                order: draw_order(id, page.page_number)?,
                bounds: f.line(p)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    *work = work.checked_sub(25 * ink.len())?;
    let hardware = hardware(
        f,
        &ink,
        Planes {
            rough,
            outside,
            cassette,
            lip,
        },
        work,
    )?;
    let sources = std::iter::once(receipt.stock_source_id.as_str())
        .chain(sign)
        .chain(hardware)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    Some((start, end, sources))
}

fn recover(page: &PageScan) -> Result<Vec<Opening>, String> {
    if page.short_pocket_cuts.is_empty() {
        return Ok(vec![]);
    }
    let by_id: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    if by_id.len() != page.primitives.len() {
        return Err(FAILURE.into());
    }
    let proof = input::verified(page, &by_id).ok_or(FAILURE)?;
    let image = image_footprints(page).ok_or(FAILURE)?;
    let signs = Signs::new(page.primitives.iter());
    let mut exclusions = physical_exclusions(page);
    exclusions.extend(image);
    exclusions.extend(page.pocket_door_cuts.iter().map(|p| p.outline));
    exclusions.extend(
        page.opening_evidence()
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    let n = page.short_pocket_cuts.len();
    let budget = page.primitives.len().saturating_add(
        n.saturating_mul(exclusions.len().saturating_add(n))
            .saturating_mul(4),
    );
    let Some(mut work) = MAX_WORK.checked_sub(budget) else {
        return Ok(vec![]);
    };
    let clear = |forms: [[Point; 4]; 2], other: [[Point; 4]; 2]| {
        forms
            .into_iter()
            .all(|q| other.into_iter().all(|p| !overlaps(q, p)))
    };
    let mut found = Vec::new();
    for (i, (r, proof)) in page.short_pocket_cuts.iter().zip(proof).enumerate() {
        if exclusions
            .iter()
            .any(|&guard| !clear([r.rough, r.chase], [guard; 2]))
            || page
                .short_pocket_cuts
                .iter()
                .enumerate()
                .any(|(j, p)| i != j && !clear([r.rough, r.chase], [p.rough, p.chase]))
        {
            continue;
        }
        let Some((start, end, source_ids)) = witness(page, r, &proof, &by_id, &signs, &mut work)
        else {
            continue;
        };
        found.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, found.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Sliding".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: None,
            swing_observations: vec![],
            source_ids,
            evidence: OpeningEvidence::AuthoredPocketSlidingDoor,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(found)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let found = recover(page)?;
    page.semantics.routing.extend(found.iter().map(route));
    page.openings.extend(found);
    Ok(())
}

pub(crate) fn rewind_recovery(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<bool, String> {
    let archived = page.as_ref();
    let opening = |o: &Opening| o.id.starts_with(PREFIX);
    let routing = |r: &RoutingItem| r.entity_id.starts_with(PREFIX);
    let existing = archived.openings.iter().filter(|o| opening(o)).count();
    let existing_routes = archived
        .semantics
        .routing
        .iter()
        .filter(|r| routing(r))
        .count();
    if !enabled || archived.short_pocket_cuts.is_empty() {
        return if existing == 0 && existing_routes == 0 && archived.short_pocket_cuts.is_empty() {
            Ok(false)
        } else {
            Err(FAILURE.into())
        };
    }
    if existing != existing_routes
        || archived
            .window_panes
            .iter()
            .any(|p| opening(&p.observation))
    {
        return Err(FAILURE.into());
    }
    if existing == 0 {
        return recover(archived)?
            .is_empty()
            .then_some(false)
            .ok_or(FAILURE.into());
    }
    let n_open = archived
        .openings
        .len()
        .checked_sub(existing)
        .ok_or(FAILURE)?;
    let n_route = archived
        .semantics
        .routing
        .len()
        .checked_sub(existing)
        .ok_or(FAILURE)?;
    if archived.openings[..n_open].iter().any(opening)
        || archived.semantics.routing[..n_route].iter().any(routing)
    {
        return Err(FAILURE.into());
    }
    let mut prior = archived.clone();
    prior.openings.truncate(n_open);
    prior.semantics.routing.truncate(n_route);
    let expected = recover(&prior)?;
    if archived.openings[n_open..] != expected
        || !archived.semantics.routing[n_route..]
            .iter()
            .zip(&expected)
            .all(|(r, o)| exact_route(r, o))
    {
        return Err(FAILURE.into());
    }
    *page = Cow::Owned(prior);
    Ok(true)
}
