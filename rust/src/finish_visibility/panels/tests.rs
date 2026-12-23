use super::*;
use crate::model::Primitive;

fn quad(x: f64) -> [Point; 4] {
    [
        Point::new(x, 0.),
        Point::new(x + 2., 0.),
        Point::new(x + 2., 60.),
        Point::new(x, 60.),
    ]
}
const A: &str = "pdf:p1:path:1:subpath:1";
const B: &str = "pdf:p1:path:2:subpath:1";

#[test]
fn layerless_junction_tiles_are_private_and_fail_closed_on_a_cut() {
    let mut h = PaintHistory::default();
    let mut paths = vec![];
    for i in 1..=3 {
        let q = quad(4. * i as f64);
        let [a, b, c, d] = q;
        let id = |part: usize| format!("pdf:p1:path:{i}:subpath:{part}");
        h.record_junction_tile(id(1), id(2), 2 * i, q);
        for (j, points) in [vec![a, b, c], vec![a, c, d]].into_iter().enumerate() {
            paths.push(Primitive {
                id: id(j + 1),
                layer: None,
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points,
                    closed: true,
                    filled: false,
                },
            });
        }
    }
    let src = paths.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut v = h.clone().certify_with_optional(1, vec![], vec![]);
    assert_eq!(v.visible_junction_tiles.len(), 3);
    assert!(v.visible_panels.is_empty());
    validate(&v, 1, &src).unwrap();
    v.visible_junction_tiles[0].corners[1].x += 0.01;
    assert!(validate(&v, 1, &src).is_err());
    // Erase only inside the wall. Widths on its two faces can both survive.
    let mut pale = h.clone();
    pale.junction_mask(8, [4.2, 10., 5.8, 10.5]);
    assert!(pale.visible_junction_tiles().is_none());
    h.record_bounds(8, Point::new(4.2, 10.), Point::new(5.8, 10.5));
    assert!(h.visible_junction_tiles().is_none());
}

#[test]
fn only_later_covers_intersecting_material_cancel_a_panel() {
    let mut h = PaintHistory::default();
    h.record_bounds(1, Point::new(0., 10.), Point::new(2., 25.));
    h.record_panel(A, 2, &quad(0.));
    h.record_panel(B, 4, &quad(4.));
    h.record_bounds(5, Point::new(2., 10.), Point::new(4., 20.));
    assert_eq!(h.visible_panels().unwrap().len(), 2);
    h.record_bounds(6, Point::new(0.1, 14.), Point::new(1.9, 15.));
    assert_eq!(
        h.visible_panels().unwrap(),
        vec![VisiblePanel {
            source_ids: vec![B.into()],
            corners: quad(4.)
        }]
    );
    h.fail();
    assert!(h.visible_panels().is_none());
}

#[test]
fn replay_rejects_false_extents_and_unrelated_sources() {
    let mut h = PaintHistory::default();
    h.record_panel(A, 2, &quad(0.));
    let mut v = h.certify_with_optional(1, vec![], vec![]);
    let p = Primitive {
        id: A.into(),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Polyline {
            points: quad(0.).to_vec(),
            closed: true,
            filled: true,
        },
    };
    let src = HashMap::from([(A, &p)]);
    validate(&v, 1, &src).unwrap();
    let panel = v.visible_panels[0].clone();
    v.visible_panels.push(panel.clone());
    assert!(validate(&v, 1, &src).is_err());
    v.visible_panels.pop();
    v.visible_panels[0].corners = quad(0.01);
    assert!(validate(&v, 1, &src).is_err());
    v.visible_panels[0] = panel;
    v.visible_panels[0].source_ids[0] = B.into();
    assert!(validate(&v, 1, &src).is_err());
}

#[test]
fn complementary_triangles_require_successive_paint_and_clear_interiors() {
    let mut h = PaintHistory::default();
    let [a, b, c, d] = quad(3.);
    h.record_panel(A, 2, &[a, b, c]);
    h.record_panel(B, 4, &[c, d, a]);
    let panels = h.visible_panels().unwrap();
    assert_eq!(panels[0].corners, quad(3.));
    assert_eq!(panels[0].source_ids, [A, B]);
    h.record_bounds(6, Point::new(4., 20.), Point::new(6., 22.));
    assert!(h.visible_panels().unwrap().is_empty());
}
