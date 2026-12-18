//! Authored precast panels with signed tags, native laminate gauge, and bounded rails.
use crate::model::{Point, Primitive, Shape};
use std::collections::{BTreeMap, BTreeSet};

const MAX_TAGS: usize = 128;
const MAX_PAINTS: usize = 512;
const MAX_RAILS: usize = 80_000;
const MIN_PANELS: usize = 6;
const MIN_SKIN_PAIRS: usize = 4;
const MAX_WORK: usize = 12_000_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Panel {
    pub(crate) start: Point,
    pub(crate) end: Point,
    pub(crate) thickness: f64,
    pub(crate) source_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    fn local(self, point: Point) -> [f64; 2] {
        match self {
            Self::Horizontal => [point.x, point.y],
            Self::Vertical => [point.y, point.x],
        }
    }

    fn point(self, along: f64, across: f64) -> Point {
        match self {
            Self::Horizontal => Point::new(along, across),
            Self::Vertical => Point::new(across, along),
        }
    }
}

#[derive(Clone, Copy)]
struct Band {
    axis: Axis,
    ends: [f64; 2],
    sides: [f64; 2],
}

impl Band {
    fn length(self) -> f64 {
        self.ends[1] - self.ends[0]
    }

    fn width(self) -> f64 {
        self.sides[1] - self.sides[0]
    }

    fn near(self, anchor: Point) -> bool {
        let [u, v] = self.axis.local(anchor);
        let along = u - u.clamp(self.ends[0], self.ends[1]);
        let across = v - v.clamp(self.sides[0], self.sides[1]);
        along.hypot(across) <= 3.5 * self.width()
    }

    fn same(self, other: Self, eps: f64) -> bool {
        self.axis == other.axis
            && self
                .ends
                .into_iter()
                .chain(self.sides)
                .zip(other.ends.into_iter().chain(other.sides))
                .all(|(a, b)| (a - b).abs() <= eps)
    }

    fn overlaps(self, other: Self, eps: f64) -> bool {
        let (u, v) = if self.axis == other.axis {
            (other.ends, other.sides)
        } else {
            (other.sides, other.ends)
        };
        self.ends[1].min(u[1]) - self.ends[0].max(u[0]) > eps
            && self.sides[1].min(v[1]) - self.sides[0].max(v[0]) > eps
    }
}

#[derive(Clone, Copy)]
struct Text<'a> {
    id: &'a str,
    text: &'a str,
    point: Point,
    height: f64,
}

struct Tag<'a> {
    family: &'a str,
    member: &'a str,
    anchor: Point,
    sources: [&'a str; 4],
}

fn identifier(text: &str) -> Option<(&str, &str)> {
    let (family, number) = text.split_once('-')?;
    ((1..=5).contains(&family.len())
        && family.bytes().all(|c| c.is_ascii_uppercase())
        && (1..=5).contains(&number.len())
        && number.bytes().all(|c| c.is_ascii_digit()))
    .then_some((family, number))
}

pub(super) fn level(text: &str) -> bool {
    let Some(unsigned) = text.strip_prefix(['+', '-']) else {
        return false;
    };
    unsigned
        .split_once(['.', ','])
        .is_some_and(|(whole, fraction)| {
            !whole.is_empty()
                && !fraction.is_empty()
                && whole
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|c| c.is_ascii_digit())
        })
}

fn unique<T>(mut candidates: impl Iterator<Item = T>) -> Option<T> {
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn witness<'a>(label: Text<'a>, nearby: &[Text<'a>]) -> Option<Tag<'a>> {
    let (family, member) = identifier(label.text)?;
    let on = |direction: Point| {
        let at = |t: Text<'_>| {
            let d = (t.point - label.point) * (1. / label.height);
            [direction.dot(d), direction.cross(d)]
        };
        let mass = unique(nearby.iter().copied().filter(|&t| {
            let [row, column] = at(t);
            (1.05..=2.3).contains(&row)
                && column.abs() < 0.15
                && t.text
                    .parse::<u64>()
                    .is_ok_and(|v| (1..=100_000_000).contains(&v))
        }))?;
        let [mass_row, _] = at(mass);
        let elevation = unique(nearby.iter().copied().filter(|&t| {
            let [row, column] = at(t);
            ((mass_row * 0.5 - row).abs() <= 0.22)
                && (0.5..=1.9).contains(&column.abs())
                && level(t.text)
        }))?;
        let [_, level_column] = at(elevation);
        let unit = unique(nearby.iter().copied().filter(|&t| {
            let [row, column] = at(t);
            (row - mass_row).abs() <= 0.26
                && column * level_column > 0.
                && (0.8..=3.2).contains(&column.abs())
                && t.text.eq_ignore_ascii_case("kg")
        }))?;
        Some(Tag {
            family,
            member,
            anchor: (label.point + mass.point + elevation.point + unit.point) * 0.25,
            sources: [label.id, elevation.id, mass.id, unit.id],
        })
    };
    unique(
        [
            Point::new(0., 1.),
            Point::new(0., -1.),
            Point::new(1., 0.),
            Point::new(-1., 0.),
        ]
        .into_iter()
        .filter_map(on),
    )
}

#[derive(Clone, Copy)]
struct Paint<'a> {
    band: Band,
    fraction: f64,
    id: &'a str,
}

fn paint<'a>(id: &'a str, points: &[Point]) -> Option<Paint<'a>> {
    if !(4..=160).contains(&points.len()) || points.iter().any(|p| !p.finite()) {
        return None;
    }
    let (x, y) = points.iter().fold(
        (
            [f64::INFINITY, f64::NEG_INFINITY],
            [f64::INFINITY, f64::NEG_INFINITY],
        ),
        |(x, y), p| {
            (
                [x[0].min(p.x), x[1].max(p.x)],
                [y[0].min(p.y), y[1].max(p.y)],
            )
        },
    );
    let dims = [x[1] - x[0], y[1] - y[0]];
    let band = if dims[0] >= dims[1] {
        Band {
            axis: Axis::Horizontal,
            ends: x,
            sides: y,
        }
    } else {
        Band {
            axis: Axis::Vertical,
            ends: y,
            sides: x,
        }
    };
    if band.width() <= 0. || band.length() < 2.3 * band.width() {
        return None;
    }
    let origin = points[0];
    let area = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(&a, &b)| (a - origin).cross(b - origin))
        .sum::<f64>()
        .abs()
        * 0.5;
    let fraction = area / (band.width() * band.length());
    (0.60..=1.001)
        .contains(&fraction)
        .then_some(Paint { band, fraction, id })
}

#[derive(Clone, Copy)]
struct Profile {
    width: f64,
    seams: [f64; 2],
}

impl Profile {
    fn eps(self) -> f64 {
        self.width * 0.004
    }

    fn same(self, other: Self) -> bool {
        (self.width - other.width).abs() <= self.eps()
            && self
                .seams
                .into_iter()
                .zip(other.seams)
                .all(|(a, b)| (a - b).abs() <= 0.015)
    }
}

fn skin_pair(a: Paint<'_>, b: Paint<'_>) -> Option<(Band, Profile)> {
    let sides = [a.band.sides[0], b.band.sides[1]];
    let width = sides[1] - sides[0];
    if a.band.axis != b.band.axis
        || width <= 0.
        || a.fraction < 0.97
        || b.fraction < 0.97
        || a.band
            .ends
            .into_iter()
            .zip(b.band.ends)
            .any(|(u, v)| (u - v).abs() > 0.003 * width)
        || a.band.length() < 7. * width
    {
        return None;
    }
    let inner = [
        (a.band.sides[1] - sides[0]) / width,
        (b.band.sides[0] - sides[0]) / width,
    ];
    let seams = if inner[0] < 0.5 {
        inner
    } else {
        [1. - inner[1], 1. - inner[0]]
    };
    if !(0.13..=0.29).contains(&seams[0])
        || !(0.28..=0.46).contains(&seams[1])
        || !(0.10..=0.24).contains(&(seams[1] - seams[0]))
    {
        return None;
    }
    Some((
        Band {
            axis: a.band.axis,
            ends: a.band.ends,
            sides,
        },
        Profile { width, seams },
    ))
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    axis: Axis,
    span: [f64; 2],
    at: f64,
    id: &'a str,
}

fn rail(id: &str, a: Point, b: Point, rounding: f64) -> Option<Rail<'_>> {
    let d = b - a;
    if !a.finite() || !b.finite() || d.norm() <= 1e-6 {
        return None;
    }
    let axis = if d.x.abs() > d.y.abs() && d.y.abs() <= d.x.abs() * 1e-5 + rounding {
        Axis::Horizontal
    } else if d.y.abs() > d.x.abs() && d.x.abs() <= d.y.abs() * 1e-5 + rounding {
        Axis::Vertical
    } else {
        return None;
    };
    let ([u, x], [v, y]) = (axis.local(a), axis.local(b));
    Some(Rail {
        axis,
        span: [u.min(v), u.max(v)],
        at: (x + y) * 0.5,
        id,
    })
}

fn cap<'a>(band: Band, plane: f64, rails: &[Rail<'a>], eps: f64) -> Option<Vec<&'a str>> {
    let mut pens = rails
        .iter()
        .copied()
        .filter(|r| {
            r.axis != band.axis
                && (r.at - plane).abs() <= eps
                && r.span[0] >= band.sides[0] - eps
                && r.span[1] <= band.sides[1] + eps
        })
        .collect::<Vec<_>>();
    pens.sort_by(|a, b| {
        a.span[0]
            .total_cmp(&b.span[0])
            .then(b.span[1].total_cmp(&a.span[1]))
            .then(a.id.cmp(b.id))
    });
    let mut cursor = band.sides[0];
    let mut sources = Vec::new();
    for pen in pens {
        if pen.span[0] > cursor + 2. * eps {
            break;
        }
        if pen.span[1] > cursor + eps {
            cursor = pen.span[1];
            sources.push(pen.id);
        }
    }
    (cursor >= band.sides[1] - 2. * eps).then_some(sources)
}

fn inner_rails<'a>(band: Band, profile: Profile, rails: &[Rail<'a>]) -> Option<[&'a str; 3]> {
    let find = |fraction: f64| {
        let target = band.sides[0] + band.width() * fraction;
        rails
            .iter()
            .filter(|r| {
                r.axis == band.axis
                    && (r.at - target).abs() <= profile.eps() * 1.5
                    && (r.span[1] - r.span[0]) >= 0.65 * band.length()
                    && r.span[0] >= band.ends[0] - profile.eps()
                    && r.span[1] <= band.ends[1] + profile.eps()
            })
            .min_by(|a, b| {
                (a.at - target)
                    .abs()
                    .total_cmp(&(b.at - target).abs())
                    .then(a.id.cmp(b.id))
            })
            .map(|r| r.id)
    };
    let [a, b] = profile.seams;
    let center = find(0.5)?;
    [([a, b]), [1. - b, 1. - a]]
        .into_iter()
        .find_map(|[u, v]| Some([center, find(u)?, find(v)?]))
}

fn panel_band(a: Rail<'_>, b: Rail<'_>, profile: Profile) -> Option<Band> {
    let eps = profile.eps();
    if a.axis != b.axis || ((b.at - a.at) - profile.width).abs() > eps {
        return None;
    }
    let len = |r: Rail<'_>| r.span[1] - r.span[0];
    let (long, short) = if len(a) >= len(b) { (a, b) } else { (b, a) };
    (len(short) >= 0.80 * len(long)
        && short.span[0] >= long.span[0] - eps
        && short.span[1] <= long.span[1] + eps)
        .then_some(Band {
            axis: a.axis,
            ends: long.span,
            sides: [a.at, b.at],
        })
}

fn stock_for<'a>(
    tag: &Tag<'a>,
    profile: Profile,
    paints: &[Paint<'a>],
    rails: &[Rail<'a>],
    work: &mut usize,
) -> Option<(Band, Panel)> {
    let eps = profile.eps();
    let near = rails
        .iter()
        .copied()
        .filter(|r| {
            let [u, v] = r.axis.local(tag.anchor);
            (v - r.at).abs() < 4.5 * profile.width
                && u >= r.span[0] - 4.5 * profile.width
                && u <= r.span[1] + 4.5 * profile.width
                && (r.span[1] - r.span[0]) >= 2.3 * profile.width
        })
        .collect::<Vec<_>>();
    *work = work.saturating_sub(
        rails
            .len()
            .saturating_add(near.len().saturating_mul(near.len())),
    );
    if *work == 0 {
        return None;
    }
    let mut stock: Option<(Band, Panel)> = None;
    for &a in &near {
        for &b in &near {
            let Some(band) = panel_band(a, b, profile).filter(|b| b.near(tag.anchor)) else {
                continue;
            };
            if stock
                .as_ref()
                .is_some_and(|(other, _)| other.same(band, eps))
            {
                continue;
            }
            *work = work.saturating_sub(rails.len().saturating_mul(6));
            if *work == 0 {
                return None;
            }
            let Some(interior) = inner_rails(band, profile, rails) else {
                continue;
            };
            let Some(first) = cap(band, band.ends[0], rails, eps) else {
                continue;
            };
            let Some(last) = cap(band, band.ends[1], rails, eps) else {
                continue;
            };
            if stock.is_some() {
                return None;
            }
            let retained = paints
                .iter()
                .filter(|p| {
                    p.band.axis == band.axis
                        && p.band.ends[0] >= band.ends[0] - eps
                        && p.band.ends[1] <= band.ends[1] + eps
                        && p.band.length() >= 0.78 * band.length()
                        && p.band.sides[0] >= band.sides[0] - eps
                        && p.band.sides[1] <= band.sides[1] + eps
                })
                .map(|p| p.id);
            let source_ids = tag
                .sources
                .into_iter()
                .chain([a.id, b.id])
                .chain(interior)
                .chain(first)
                .chain(last)
                .chain(retained)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(str::to_owned)
                .collect();
            let axis = (a.at + b.at) * 0.5;
            stock = Some((
                band,
                Panel {
                    start: band.axis.point(band.ends[0], axis),
                    end: band.axis.point(band.ends[1], axis),
                    thickness: band.width(),
                    source_ids,
                },
            ));
        }
    }
    stock
}

fn profile_for(tags: &[Tag<'_>], paints: &[Paint<'_>]) -> Option<Profile> {
    let mut groups: Vec<(Profile, BTreeMap<&str, Axis>)> = Vec::new();
    for &a in paints {
        for &b in paints {
            let Some((band, profile)) = skin_pair(a, b) else {
                continue;
            };
            let Some(tag) = unique(tags.iter().filter(|tag| band.near(tag.anchor))) else {
                continue;
            };
            let index = groups
                .iter()
                .position(|(old, _)| old.same(profile))
                .unwrap_or(groups.len());
            if index == groups.len() {
                groups.push((profile, BTreeMap::new()));
            }
            groups[index].1.insert(tag.sources[0], band.axis);
        }
    }
    unique(groups.into_iter().filter_map(|(shape, witnesses)| {
        (witnesses.len() >= MIN_SKIN_PAIRS
            && witnesses.values().copied().collect::<BTreeSet<_>>().len() == 2)
            .then_some(shape)
    }))
}

pub(crate) fn detect(primitives: &[Primitive], width: f64, height: f64) -> Option<Vec<Panel>> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return None;
    }
    let inside =
        |p: Point| p.finite() && (0. ..=width).contains(&p.x) && (0. ..=height).contains(&p.y);
    let text: Vec<_> = primitives
        .iter()
        .filter_map(|p| {
            let Shape::Text { at, value, height } = &p.shape else {
                return None;
            };
            (p.id.starts_with("pdf:p")
                && p.id.contains(":text:")
                && inside(*at)
                && height.is_finite()
                && *height > 0.)
                .then_some(Text {
                    id: &p.id,
                    text: value.trim(),
                    point: *at,
                    height: *height,
                })
        })
        .collect();
    let labels = text
        .iter()
        .copied()
        .filter(|t| identifier(t.text).is_some())
        .collect::<Vec<_>>();
    if !(MIN_PANELS..=MAX_TAGS).contains(&labels.len())
        || text.len().saturating_mul(labels.len()) > MAX_WORK
    {
        return None;
    }
    let mut families: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for label in labels {
        let nearby = text
            .iter()
            .copied()
            .filter(|t| t.id != label.id && t.point.distance(label.point) < 4. * label.height)
            .collect::<Vec<_>>();
        if let Some(tag) = witness(label, &nearby) {
            families.entry(tag.family).or_default().push(tag);
        }
    }
    let tags = unique(families.into_values().filter(|tags| {
        tags.len() >= MIN_PANELS
            && tags.iter().map(|t| t.member).collect::<BTreeSet<_>>().len() >= 3
    }))?;
    let mut rails = Vec::new();
    let mut paints = Vec::new();
    for p in primitives
        .iter()
        .filter(|p| p.id.starts_with("pdf:p") && p.id.contains(":path:"))
    {
        match &p.shape {
            Shape::Line { start, end } if inside(*start) && inside(*end) => {
                // A finite cap can contain one seam displaced by native PDF
                // coordinate rounding. This does not expand the panel planes.
                rails.extend(rail(&p.id, *start, *end, width.max(height) * 1e-6))
            }
            Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } if points.iter().copied().all(inside) => paints.extend(paint(&p.id, points)),
            _ => (),
        }
        if rails.len() > MAX_RAILS || paints.len() > MAX_PAINTS {
            return None;
        }
    }
    let profile = profile_for(&tags, &paints)?;
    let mut work = MAX_WORK;
    let mut results: Vec<(Band, Panel)> = Vec::new();
    let images = primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Image { min, max } if min.finite() && max.finite() => Some(Band {
                axis: Axis::Horizontal,
                ends: [min.x.min(max.x), min.x.max(max.x)],
                sides: [min.y.min(max.y), min.y.max(max.y)],
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    for tag in &tags {
        let candidate = stock_for(tag, profile, &paints, &rails, &mut work);
        if work == 0 {
            return None;
        }
        if let Some((band, panel)) = candidate {
            if images.iter().any(|&image| image.overlaps(band, 0.)) {
                continue;
            }
            if results
                .iter()
                .any(|(prior, _)| prior.overlaps(band, profile.eps()))
            {
                return None;
            }
            results.push((band, panel));
        }
    }
    if results.len() < MIN_PANELS || 4 * results.len() < 3 * tags.len() {
        return None;
    }
    results.sort_by(|(a, _), (b, _)| {
        a.axis
            .cmp(&b.axis)
            .then(a.sides[0].total_cmp(&b.sides[0]))
            .then(a.ends[0].total_cmp(&b.ends[0]))
    });
    Some(results.into_iter().map(|(_, panel)| panel).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: Profile = Profile {
        width: 10.,
        seams: [0.2, 0.375],
    };

    fn rails(lo: f64, hi: f64) -> Vec<Rail<'static>> {
        [
            (0., "first-skin"),
            (2., "first-seam"),
            (3.75, "second-seam"),
            (5., "axis-rail"),
            (10., "last-skin"),
        ]
        .into_iter()
        .map(|(y, id)| rail(id, Point::new(lo, y), Point::new(hi, y), 1e-5).unwrap())
        .chain(
            [(lo, "first-cap"), (hi, "last-cap")]
                .into_iter()
                .map(|(x, id)| rail(id, Point::new(x, 0.), Point::new(x, 10.), 1e-5).unwrap()),
        )
        .collect()
    }

    fn tagged(x: f64) -> Tag<'static> {
        Tag {
            family: "PC",
            member: "2",
            anchor: Point::new(x, 15.),
            sources: ["tag", "elevation", "mass", "unit"],
        }
    }

    #[test]
    fn opposing_rails_with_incomplete_cap_are_withheld() {
        let mut original = rails(0., 80.);
        let mut budget = MAX_WORK;
        let observed = stock_for(&tagged(40.), PROFILE, &[], &original, &mut budget);
        assert!(observed.is_some());
        original.last_mut().unwrap().span[0] = 0.5;
        let blocked = stock_for(&tagged(40.), PROFILE, &[], &original, &mut budget);
        assert!(blocked.is_none());
    }

    #[test]
    fn matching_stock_keeps_the_finite_gap_between_neighboring_panels() {
        let mut original = rails(0., 80.);
        original.extend(rails(80.5, 160.));
        let mut budget = MAX_WORK;
        let (_, left) = stock_for(&tagged(40.), PROFILE, &[], &original, &mut budget).unwrap();
        let (_, right) = stock_for(&tagged(120.), PROFILE, &[], &original, &mut budget).unwrap();
        assert_eq!(left.end, Point::new(80., 5.));
        assert_eq!(right.start, Point::new(80.5, 5.));
    }
}
