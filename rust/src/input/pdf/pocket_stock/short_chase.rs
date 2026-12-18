//! Source-only cut certificates for pocket doors with a short solid heel.
use super::super::white_nested;
use super::*;
use crate::input::raster::PdfRoute;

const DRAW_WINDOW: u64 = 96;
const MAX_INK: usize = 128;

/// A perpendicular finish may obscure the outer edge of a short return.
/// Verify the inner three quarters independently during the paint pass.
fn inset_heel(form: Form) -> [Point; 4] {
    let [a, b, c, d] = form.outline();
    [a + (b - a) * 0.25, b, c, d + (c - d) * 0.25]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub stock_source_id: String,
    #[serde(default, skip_serializing_if = "no_rails")]
    pub visible_rails: bool,
    #[serde(default, skip_serializing_if = "no_rails")]
    pub inset_heel: bool,
    pub rough_source_id: String,
    pub chase_source_id: String,
    pub rough: [Point; 4],
    pub chase: [Point; 4],
    pub ink_source_ids: Vec<String>,
}

struct Seed {
    order: u64,
    form: Form,
    layer: String,
    cut: Option<(u64, [Point; 4])>,
    chase: Option<(u64, [Point; 4])>,
    ink: Vec<u64>,
    ambiguous: bool,
}

pub(super) struct Tracker {
    heel: VisibleFills<(u64, u8)>,
    clear: VisibleFills<u64>,
    ink: VisibleFills<(u64, u8)>,
    seeds: Vec<Seed>,
    exhausted: bool,
}

impl Tracker {
    pub(super) fn new(bounds: Rect) -> Self {
        Self {
            heel: VisibleFills::new(bounds),
            clear: VisibleFills::new(bounds),
            ink: VisibleFills::new(bounds),
            seeds: vec![],
            exhausted: false,
        }
    }

    pub(super) fn unknown(&mut self, bounds: Option<Rect>) {
        self.heel.unknown(bounds);
        self.clear.unknown(bounds);
        self.ink.unknown(bounds);
    }

    pub(super) fn paint(
        &mut self,
        path: u64,
        subs: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        layer: Option<&str>,
        even_odd: bool,
    ) {
        if self.exhausted {
            return;
        }
        let safe = !g.finish_clip_unsafe && g.uncertain_clip.is_none();
        // Paper-white paint is intentionally omitted from emitted geometry.
        // Its independent native-mask predicate still sees these draw events.
        let tone = if fill && !stroke && white_nested::white(g) {
            Some(1.)
        } else {
            (fill && !stroke && safe)
                .then(|| g.opaque_native_ink().and_then(gray))
                .flatten()
        };
        if fill && g.fill_alpha != 0. && !self.seeds.is_empty() {
            self.heel.paint_clipped(subs, g, even_odd, |_| true);
            self.ink.paint_clipped(subs, g, even_odd, |_| true);
            if tone != Some(1.) {
                self.clear.paint_clipped(subs, g, even_odd, |_| true);
            }
        }
        if stroke && g.stroke_alpha != 0. && (g.white_pen || g.masked || !g.pen_state_safe) {
            self.heel.white_stroke(subs, g);
            self.clear.white_stroke(subs, g);
            self.ink.white_stroke(subs, g);
        }
        let Some(layer) = layer.filter(|s| named_interior(s)) else {
            return;
        };
        if tone.is_some_and(|t| (0.15..=0.93).contains(&t))
            && let [s] = subs
            && s.curves == 0
            && let Some(form) = Form::short(&s.ps)
            && g.contains_footprint(&form.outline())
        {
            if self.seeds.len() >= MAX_SEEDS {
                self.exhausted = true;
                return;
            }
            form.track_stock(&mut self.heel, path, g);
            self.heel.add((path, 3), inset_heel(form));
            self.seeds.push(Seed {
                order: path,
                form,
                layer: layer.to_owned(),
                cut: None,
                chase: None,
                ink: vec![],
                ambiguous: false,
            });
        }
        if tone == Some(1.)
            && let Some(quad) = material::paint_rectangle(subs)
            && g.contains_footprint(&quad)
        {
            for seed in self
                .seeds
                .iter_mut()
                .rev()
                .take_while(|s| path.saturating_sub(s.order) <= 64)
                .filter(|s| s.layer == layer && !s.ambiguous)
            {
                let slot = if seed.form.rough_cut(quad) {
                    &mut seed.cut
                } else if seed.form.white_chase(&quad) && seed.cut.is_some() {
                    &mut seed.chase
                } else {
                    continue;
                };
                if slot.replace((path, quad)).is_some() {
                    seed.ambiguous = true;
                    continue;
                }
                self.clear.add(path, quad);
            }
        }
        if stroke
            && !fill
            && safe
            && !self.seeds.is_empty()
            && let Some((ends, w)) = dark_hardware_pen(subs, g)
        {
            let mut used = false;
            for seed in self
                .seeds
                .iter_mut()
                .rev()
                .take_while(|s| path.saturating_sub(s.order) <= DRAW_WINDOW + 64)
                .filter(|s| s.layer == layer && !s.ambiguous)
            {
                let (Some((_, cut)), Some((after, _))) = (seed.cut, seed.chase) else {
                    continue;
                };
                if path <= after
                    || path - after > DRAW_WINDOW
                    || !ink_in_cut(seed.form, cut, ends, w)
                {
                    continue;
                }
                if seed.ink.len() >= MAX_INK {
                    seed.ambiguous = true;
                    continue;
                }
                seed.ink.push(path);
                used = true;
            }
            if used {
                self.track_pen(path, ends, w, g);
            }
        }
    }

    fn track_pen(&mut self, path: u64, ends: [Point; 2], width: f64, g: &Graphics) {
        let [a, b] = ends;
        let u = (b - a).unit();
        let n = Point::new(-u.y, u.x) * width;
        let axial = u * (width * 0.12).min(a.distance(b) * 0.12);
        for (i, side) in [-1., 1.].into_iter().enumerate() {
            // A later white fill can meet the center of a drawn rail. Ink on
            // either side still proves an uninterrupted visible stroke.
            let q = [
                a + axial + n * (side * 0.15),
                b - axial + n * (side * 0.15),
                b - axial + n * (side * 0.29),
                a + axial + n * (side * 0.29),
            ];
            if g.contains_footprint(&q) {
                self.ink.add((path, i as u8), q);
            }
        }
    }

    pub(super) fn finish(&mut self, primitives: &[Primitive], page: u32) -> Vec<Receipt> {
        if self.exhausted || self.seeds.is_empty() {
            return vec![];
        }
        let Some(bounds) = Rect::points(&self.seeds[0].form.outline()) else {
            return vec![];
        };
        let heel = std::mem::replace(&mut self.heel, VisibleFills::new(bounds)).ids();
        let clear = std::mem::replace(&mut self.clear, VisibleFills::new(bounds)).ids();
        let ink = std::mem::replace(&mut self.ink, VisibleFills::new(bounds)).ids();
        let by_id: HashMap<_, _> = primitives.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut receipts = Vec::new();
        for seed in std::mem::take(&mut self.seeds) {
            let (Some((cut, rough)), Some((slot, chase))) = (seed.cut, seed.chase) else {
                continue;
            };
            let heel_visible = heel.binary_search(&(seed.order, 0)).is_ok();
            let cut_visible = clear.binary_search(&cut).is_ok();
            let chase_visible = clear.binary_search(&slot).is_ok();
            let both_rails = [1, 2]
                .into_iter()
                .all(|i| heel.binary_search(&(seed.order, i)).is_ok());
            if seed.ambiguous
                || !cut_visible
                || !chase_visible
                || (!heel_visible && (!both_rails || heel.binary_search(&(seed.order, 3)).is_err()))
            {
                continue;
            }
            let receipt = Receipt {
                stock_source_id: source_id(page, seed.order),
                visible_rails: both_rails,
                inset_heel: !heel_visible,
                rough_source_id: source_id(page, cut),
                chase_source_id: source_id(page, slot),
                rough,
                chase,
                ink_source_ids: seed
                    .ink
                    .into_iter()
                    .filter(|&n| {
                        ink.binary_search(&(n, 0)).is_ok() || ink.binary_search(&(n, 1)).is_ok()
                    })
                    .filter_map(|n| {
                        let id = source_id(page, n);
                        let pen = native_pen(by_id.get(id.as_str())?, page)?;
                        // The imported pen can lack a certified width after
                        // clipping or overpaint. Optional context ink is not
                        // material evidence. The exact hardware still has to
                        // replay using the independently surviving strokes.
                        (pen.layer == seed.layer
                            && ink_in_cut(seed.form, rough, pen.points, pen.width))
                        .then_some(id)
                    })
                    .collect(),
            };
            if receipt.geometry(page, &by_id).is_some() {
                receipts.push(receipt);
            }
        }
        // Later partial returns must not change the sequence IDs of full doors.
        receipts.sort_by_key(|r| r.inset_heel);
        receipts
    }
}

fn dark_hardware_pen(subs: &[Subpath], g: &Graphics) -> Option<([Point; 2], f64)> {
    let [s] = subs else { return None };
    let [a, b] = s.ps.as_slice() else { return None };
    let w = g.pen_width * g.ctm.similarity()?;
    (s.curves == 0
        && !s.closed
        && a != b
        && a.finite()
        && b.finite()
        && w.is_finite()
        && w > 0.
        && g.stroke
        && g.stroke_device.is_some()
        && g.stroke_alpha == 1.
        && g.stroke_ink
            .and_then(gray)
            .is_some_and(|v| (0.0..=0.25).contains(&v))
        && g.default_rendering_intent
        && g.undashed_pen
        && !g.dashed
        && g.pen_state_safe
        && g.material_state_safe
        && !g.masked)
        .then_some(([*a, *b], w))
}

fn ink_in_cut(form: Form, cut: [Point; 4], ends: [Point; 2], w: f64) -> bool {
    let Some([[mouth, stop], [lo, hi]]) = form.local_rectangle(cut) else {
        return false;
    };
    let eps = form.eps;
    (0.005 * form.width()..=0.25 * form.width()).contains(&w)
        && ends.into_iter().map(|p| form.local(p)).all(|p| {
            (mouth - eps..=stop + eps).contains(&p.x) && (lo - eps..=hi + eps).contains(&p.y)
        })
}

pub(crate) struct Geometry<'a> {
    pub(crate) heel: [Point; 4],
    pub(crate) source: &'a Primitive,
}

impl Receipt {
    pub(crate) fn geometry<'a>(
        &self,
        page: u32,
        primitives: &HashMap<&str, &'a Primitive>,
    ) -> Option<Geometry<'a>> {
        let stock = order(&self.stock_source_id, page)?;
        let rough = order(&self.rough_source_id, page)?;
        let chase = order(&self.chase_source_id, page)?;
        let p = *primitives.get(self.stock_source_id.as_str())?;
        let form = Form::short(filled(p)?)?;
        if self.inset_heel && !self.visible_rails {
            return None;
        }
        let layer = p.layer.as_deref()?;
        if !(stock < rough && rough < chase && chase - stock <= 64)
            || primitives.contains_key(self.rough_source_id.as_str())
            || primitives.contains_key(self.chase_source_id.as_str())
            || !form.rough_cut(self.rough)
            || !form.white_chase(&self.chase)
            || !(25..=MAX_INK).contains(&self.ink_source_ids.len())
        {
            return None;
        }
        let mut prior = chase;
        for id in &self.ink_source_ids {
            let pen = native_pen(primitives.get(id.as_str())?, page)?;
            if pen.order <= prior
                || pen.order - chase > DRAW_WINDOW
                || pen.layer != layer
                || !ink_in_cut(form, self.rough, pen.points, pen.width)
            {
                return None;
            }
            prior = pen.order;
        }
        Some(Geometry {
            heel: if self.inset_heel {
                inset_heel(form)
            } else {
                form.outline()
            },
            source: p,
        })
    }
}

pub(crate) fn verified<'a>(
    page: &PageScan,
    primitives: &HashMap<&str, &'a Primitive>,
) -> Option<Vec<Geometry<'a>>> {
    if page.short_pocket_cuts.is_empty() {
        return Some(vec![]);
    }
    if page.short_pocket_cuts.len() > MAX_SEEDS
        || page.pdf_input.as_ref()?.route == PdfRoute::Raster
    {
        return None;
    }
    let mut owners = HashSet::new();
    page.short_pocket_cuts
        .iter()
        .map(|receipt| {
            if !owners.insert(receipt.stock_source_id.as_str()) {
                return None;
            }
            receipt.geometry(page.page_number, primitives)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::pdf::Mat;

    #[test]
    fn short_heel_is_a_cut_certificate_only_while_native_ink_survives() {
        let p = Point::new;
        let zone = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        let outline = [
            p(5., 24.),
            p(5., 28.),
            p(45., 28.),
            p(45., 27.),
            p(7., 27.),
            p(7., 25.),
            p(45., 25.),
            p(45., 24.),
        ];
        assert!(Form::short(&outline).is_some());
        assert!(Form::new(&outline).is_none());
        let rough = [p(45., 23.6), p(90., 23.6), p(90., 28.4), p(45., 28.4)];
        let chase = [p(7., 25.), p(45.55, 25.), p(45.55, 27.), p(7., 27.)];
        let layer = "Interior wall";
        let sub = |points: &[Point], closed| Subpath {
            ps: points.to_vec(),
            closed,
            lines: points.len() - 1,
            curves: 0,
            curve_bounds: None,
        };
        let primitive = |n, shape, stroke_width| Primitive {
            id: source_id(1, n),
            layer: Some(layer.to_owned()),
            stroke_width,
            layer_category_override: None,
            shape,
        };
        for case in 0..7 {
            let mut t = Tracker::new(zone);
            let mut g = Graphics::new(Mat::ID, zone);
            g.pen_width = 0.15;
            g.fill_ink = Some(NativeInk::Gray([0.7_f64.to_bits()]));
            t.paint(
                1,
                &[sub(&outline, true)],
                &g,
                true,
                false,
                Some(layer),
                false,
            );
            let mut source = vec![primitive(
                1,
                Shape::Polyline {
                    points: outline.to_vec(),
                    filled: true,
                    closed: true,
                },
                None,
            )];
            g.fill = false;
            g.fill_ink = Some(NativeInk::Gray([1_f64.to_bits()]));
            t.paint(2, &[sub(&rough, true)], &g, true, false, Some(layer), false);
            t.paint(3, &[sub(&chase, true)], &g, true, false, Some(layer), false);
            for n in 4..29 {
                let y = 24. + 0.16 * (n - 4) as f64;
                let [start, end] = [p(50., y), p(85., y)];
                t.paint(
                    n,
                    &[sub(&[start, end], false)],
                    &g,
                    false,
                    true,
                    Some(layer),
                    false,
                );
                source.push(primitive(n, Shape::Line { start, end }, Some(0.15)));
            }
            match case {
                1 => t.paint(30, &[sub(&rough, true)], &g, true, false, None, false),
                2 => t.unknown(Rect::points(&chase)),
                3 => t.unknown(Some(Rect {
                    l: 91.,
                    t: 30.,
                    r: 99.,
                    b: 55.,
                })),
                // An overpaint inside one shoulder invalidates both-rail
                // placement, but the door and the heel remain visible.
                4 => t.paint(
                    30,
                    &[sub(
                        &[p(20., 24.2), p(22., 24.2), p(22., 24.8), p(20., 24.8)],
                        true,
                    )],
                    &g,
                    true,
                    false,
                    None,
                    false,
                ),
                5 | 6 => t.unknown(Some(Rect {
                    l: 4.9,
                    t: 24.5,
                    r: if case == 5 { 5.3 } else { 6. },
                    b: 26.,
                })),
                _ => {}
            }
            let found = t.finish(&source, 1);
            let expected = usize::from(matches!(case, 0 | 3 | 4 | 5));
            assert_eq!(found.len(), expected, "case {case}");
            if let [r] = found.as_slice() {
                assert_eq!(r.rough, rough);
                assert_eq!(r.chase, chase);
                assert_eq!(r.ink_source_ids.len(), 25);
                assert_eq!(r.visible_rails, case != 4);
                assert_eq!(r.inset_heel, case == 5);
            }
        }
    }
}
