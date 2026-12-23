//! A CAD wall-pattern path may contain exactly two triangular fill/stroke
//! subpaths. Their overlapping bounding boxes normally veto solid emission.
//! Keep both original outlines unchanged and certify their union only if
//! neither fill rule can produce a hole and the seam cannot erase material.
use super::{Graphics, Point, Subpath, visibility::NativeInk};
use crate::{finish_visibility::PaintHistory, placement::paired_fill};

/// A midtone plotting stroke can be tested for contact with the outside
/// of a panel. It can never establish the panel or certify an opaque pen.
pub(super) fn gray(ink: NativeInk) -> bool {
    match ink {
        NativeInk::Gray([g]) => f64::from_bits(g) <= 0.70,
        NativeInk::Rgb(rgb) => {
            let [r, g, b] = rgb.map(f64::from_bits);
            let max = r.max(g).max(b);
            max <= 0.70 && max - r.min(g).min(b) <= 0.04
        }
        _ => false,
    }
}

fn opaque_union(subs: &[Subpath], g: &Graphics, junction: bool) -> Option<[Point; 4]> {
    let [a, b] = subs else { return None };
    if !a.closed
        || !b.closed
        || a.curves != 0
        || b.curves != 0
        || g.finish_clip_unsafe
        || g.uncertain_clip.is_some()
        || !g.stock_state_safe
        || !g.stroke
        || g.stroke_alpha != 1.
        || g.white_pen
        || g.pen_width != 0.
        || !g.undashed_pen
        || g.stroke_device != g.fill_device
        || g.material_cell.is_some()
    {
        return None;
    }
    let ink = g.opaque_native_ink()?;
    if Some(ink) != g.stroke_ink {
        return None;
    }
    // Keep ICC and spot aliases excluded. Layerless junctions have
    // independent dark strokes and are certified in a separate ledger.
    let gray = match ink {
        NativeInk::Gray([v]) => f64::from_bits(v),
        NativeInk::Rgb([r, g, b]) if r == g && g == b => f64::from_bits(r),
        _ => return None,
    };
    let limit = if junction { 0.8 } else { 0.5 };
    if !(0.0..limit).contains(&gray) {
        return None;
    }
    let corners = paired_fill::rectangle(&a.ps, &b.ps)?;
    (g.contains_footprint(&corners) && g.contains_subpath(a, true) && g.contains_subpath(b, true))
        .then_some(corners)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn observe(
    history: &mut PaintHistory,
    path_id: &str,
    order: u64,
    subs: &[Subpath],
    g: &Graphics,
    layer: Option<&str>,
    fill: bool,
    stroke: bool,
) {
    if fill
        && stroke
        && layer.is_none()
        && !g.panel_overprint
        && g.panel_state_safe
        && let Some(prefix) = path_id.strip_suffix(":subpath:1")
        && let Some(corners) = opaque_union(subs, g, true)
    {
        history.record_junction_tile(
            path_id.to_owned(),
            format!("{prefix}:subpath:2"),
            order,
            corners,
        );
    }
    if fill
        && stroke
        && subs.len() == 2
        && layer.is_some_and(paired_fill::accepts)
        && let Some(prefix) = path_id.strip_suffix(":subpath:1")
        && let Some(corners) = opaque_union(subs, g, false)
    {
        history.record_panel_pair(
            path_id.to_owned(),
            format!("{prefix}:subpath:2"),
            order,
            corners,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Mat, Rect, strokes::Device};
    use super::*;

    fn example() -> ([Subpath; 2], Graphics) {
        let rect = Rect {
            l: 2.,
            t: 4.,
            r: 6.,
            b: 45.,
        };
        let [a, b, c, d] = rect.corners();
        let paths = [vec![a, b, c], vec![c, d, a]].map(|ps| Subpath {
            ps,
            closed: true,
            lines: 2,
            ..Default::default()
        });
        let mut g = Graphics::new(Mat::ID, rect);
        g.pen_width = 0.;
        g.fill_device = Some(Device::Rgb);
        g.stroke_device = g.fill_device;
        g.fill_ink = Some(NativeInk::Rgb([0.38_f64.to_bits(); 3]));
        g.stroke_ink = g.fill_ink;
        (paths, g)
    }

    #[test]
    fn only_an_exact_pair_has_no_hole() {
        let (mut paths, g) = example();
        assert_eq!(
            opaque_union(&paths, &g, false),
            Some(g.clip.unwrap().corners())
        );
        assert!(
            opaque_union(
                &[paths[0].clone(), paths[1].clone(), paths[0].clone()],
                &g,
                false
            )
            .is_none()
        );
        paths[1].ps[0].y -= 0.001;
        assert!(opaque_union(&paths, &g, false).is_none());
    }

    #[test]
    fn uncertain_or_erasing_paint_cannot_prove_a_body() {
        let (paths, g) = example();
        let bad: &[fn(&mut Graphics)] = &[
            |g| g.masked = true,
            |g| g.stroke_alpha = 0.5,
            |g| g.fill_alpha = 0.5,
            |g| g.clip.as_mut().unwrap().t += 0.1,
            |g| g.finish_clip_unsafe = true,
            |g| g.pen_width = 1.,
            |g| g.stroke_ink = Some(NativeInk::Rgb([1_f64.to_bits(); 3])),
            |g| {
                g.fill_ink = Some(NativeInk::Rgb([0.8_f64.to_bits(); 3]));
                g.stroke_ink = g.fill_ink;
            },
            |g| {
                g.fill_ink = Some(NativeInk::Rgb([0, 0, 0.1_f64.to_bits()]));
                g.stroke_ink = g.fill_ink;
            },
        ];
        for mutate in bad {
            let mut altered = g.clone();
            mutate(&mut altered);
            assert!(opaque_union(&paths, &altered, false).is_none());
            assert!(opaque_union(&paths, &altered, true).is_none());
        }
    }
}
