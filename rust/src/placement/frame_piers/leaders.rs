//! Distinguish a note pointer from an opaque mask. Only the triangle of a
//! proven, exterior leader can pass a guard on a measured structural return.
use super::*;

pub(super) fn shaft<'a>(
    page: &'a PageScan,
    tip: &Primitive,
    run: &Run<'_>,
) -> Option<&'a Primitive> {
    verify(page, tip, run, false)
}

pub(super) fn local_shaft<'a>(
    page: &'a PageScan,
    tip: &Primitive,
    run: &Run<'_>,
) -> Option<&'a Primitive> {
    verify(page, tip, run, true)
}

fn verify<'a>(
    page: &'a PageScan,
    tip: &Primitive,
    run: &Run<'_>,
    local: bool,
) -> Option<&'a Primitive> {
    let Shape::Polyline {
        points,
        filled: true,
        closed: true,
    } = &tip.shape
    else {
        return None;
    };
    let [p, q, r] = points.as_slice() else {
        return None;
    };
    let t = run.t;
    if !tip.id.starts_with("pdf:")
        || tip.id.contains(":clip:")
        || tip.layer_category_override.is_some()
        || run.ends.iter().flatten().count() != 1
        || !run.ends.iter().flatten().all(|j| j.both_casings_visible)
        || !tip
            .layer_name()
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| {
                s.eq_ignore_ascii_case("note")
                    || s.eq_ignore_ascii_case("notes")
                    || local && s.eq_ignore_ascii_case("symbol")
            })
    {
        return None;
    }
    let [a, b, c] = [*p, *q, *r].map(|z| orient(z, run.vertical));
    let mid = (a + c) * 0.5;
    let d = b - mid;
    let n = c - a;
    let sign = (mid.y - run.y).signum();
    let margin = if local { 0.7 * t } else { t };
    let short_head = local
        && (0.84..1.05).contains(&(d.norm() / t))
        && (0.31..0.35).contains(&(n.norm() / d.norm()))
        && (b.y - run.y).abs() < 0.1 * t
        && sign * (mid.y - run.y) > 0.4 * t;
    if !(short_head || (1.3..1.95).contains(&(d.norm() / t)))
        || !(0.27..0.39).contains(&(n.norm() / d.norm()))
        || n.unit().dot(d.unit()).abs() > if short_head { 0.03 } else { 0.02 }
        || [a, c]
            .iter()
            .any(|p| sign * (p.y - run.y) < (if short_head { 0.30 } else { 0.61 }) * t)
        || (b.y - run.y).abs() > 0.42 * t
        || b.x < run.l + margin
        || b.x > run.r - margin
        || [a, b, c].iter().any(|v| v.x <= run.l || v.x >= run.r)
    {
        return None;
    }
    let mut shafts = page.primitives.iter().filter(|v| {
        if v.layer != tip.layer
            || v.layer_category_override.is_some()
            || !v.id.starts_with("pdf:")
            || v.id.contains(":clip:")
            || !v
                .stroke_width
                .is_some_and(|w| (0.065..0.14).contains(&(w / t)))
        {
            return false;
        }
        let Shape::Polyline {
            points,
            filled: false,
            closed: false,
        } = &v.shape
        else {
            return false;
        };
        let (first, elbow, last) = match points.as_slice() {
            [first, elbow, last] => (first, elbow, last),
            [first, elbow, split, last]
                if local
                    && ((split.x == elbow.x && last.x == elbow.x)
                        || (split.y == elbow.y && last.y == elbow.y))
                    && (*split - *elbow).dot(*last - *split) > 0. =>
            {
                (first, elbow, last)
            }
            _ => return false,
        };
        let [first, elbow, last] = [*first, *elbow, *last].map(|p| orient(p, run.vertical));
        // A short shaft still has to reach a distinct elbow and a
        // straight horizontal or vertical landing well outside the wall.
        let short_landing = local
            && first.distance(elbow) > d.norm()
            && (last.x == elbow.x || last.y == elbow.y)
            && sign * (elbow.y - run.y) > t
            && (first - elbow).unit().cross((last - elbow).unit()).abs() > 0.22;
        first.distance(mid) < 0.012 * t
            && (!short_head
                || first.distance(elbow) > 3. * d.norm() && sign * (elbow.y - run.y) > 2. * t)
            && (first.distance(elbow) > 2. * d.norm() || short_landing)
            && (first - elbow).unit().dot(d.unit()) > 0.9999
            && (last - elbow).norm() > 0.35 * t
            && sign * (last.y - run.y) > t
    });
    let candidate = shafts.next()?;
    shafts.next().is_none().then_some(candidate)
}
