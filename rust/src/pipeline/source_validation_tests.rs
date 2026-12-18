use super::*;
use crate::placement::insulation::MaterialTile;

fn source(id: &str) -> Primitive {
    Primitive {
        id: id.into(),
        layer: None,
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Line {
            start: Point::new(0., 0.),
            end: Point::new(10., 0.),
        },
    }
}

fn tile(id: &str) -> MaterialTile {
    // The invalid cell also tests that ID errors still precede geometry errors.
    MaterialTile {
        id: id.into(),
        layer: None,
        outline: [Point::new(0., 0.); 4],
        origin: Point::new(0., 0.),
        repeat: Point::new(1., 0.),
        across: Point::new(0., 1.),
        strokes: vec![],
    }
}

fn original(
    primitives: &[Primitive],
    tiles: &[MaterialTile],
    paint: Option<&[String]>,
) -> Result<(), String> {
    // Frozen collection semantics; every validation branch is shared so only
    // the duplicate-ID algorithm differs, rather than a second validator.
    let mut ids = BTreeSet::new();
    validate_sources_with_ids(7, primitives, tiles, paint, |id| ids.insert(id))
}

fn compare(
    primitives: &[Primitive],
    tiles: &[MaterialTile],
    paint: Option<&[String]>,
) -> Result<(), String> {
    let expected = original(primitives, tiles, paint);
    // Different randomized tables must report the same complete error string.
    for _ in 0..3 {
        assert_eq!(validate_sources(7, primitives, tiles, paint), expected);
    }
    expected
}

#[test]
fn source_id_hashing_preserves_identity_and_error_precedence() {
    let mut sources = vec![
        source("a"),
        source("A"),
        source(" a"),
        source("æ"),
        source("a\0b"),
    ];
    assert_eq!(compare(&sources, &[], None), Ok(()));
    for index in 0..sources.len() {
        let mut duplicate = sources.clone();
        duplicate.push(sources[index].clone());
        assert_eq!(
            compare(&duplicate, &[], None).unwrap_err(),
            "duplicate or empty source ID on page 7"
        );
    }
    sources.push(source(""));
    assert_eq!(
        compare(&sources, &[], None).unwrap_err(),
        "duplicate or empty source ID on page 7"
    );
    sources[0].stroke_width = Some(f64::NAN);
    assert_eq!(
        compare(&sources, &[], None).unwrap_err(),
        "invalid stroke width at source a"
    );
    sources.reverse();
    assert_eq!(
        compare(&sources, &[], None).unwrap_err(),
        "duplicate or empty source ID on page 7"
    );
}

#[test]
fn source_id_hashing_preserves_paint_and_tile_collision_errors() {
    let sources = vec![source("a"), source("b")];
    assert_eq!(
        compare(&sources, &[tile("a")], None).unwrap_err(),
        "duplicate or empty material source ID on page 7"
    );
    assert_eq!(
        compare(&sources, &[tile("")], None).unwrap_err(),
        "duplicate or empty material source ID on page 7"
    );
    assert_eq!(
        compare(&sources, &[tile("c"), tile("c")], None).unwrap_err(),
        "duplicate or empty material source ID on page 7"
    );
    assert_eq!(
        compare(&sources, &[tile("c")], None).unwrap_err(),
        "invalid painted material cell or finite paint geometry"
    );
    assert_eq!(
        compare(&sources, &[tile("a")], Some(&["z".into()])).unwrap_err(),
        "missing PDF placement paint source"
    );
    assert_eq!(
        compare(&sources, &[], Some(&["b".into(), "a".into()])).unwrap_err(),
        "invalid ordered PDF placement paint sources"
    );
    assert_eq!(
        compare(&sources, &[], Some(&["a".into()])).unwrap_err(),
        "placement paint must reference a filled rectangle"
    );
    let mut painted = source("a");
    painted.shape = Shape::Polyline {
        points: vec![
            Point::new(0., 0.),
            Point::new(10., 0.),
            Point::new(10., 1.),
            Point::new(0., 1.),
        ],
        closed: true,
        filled: true,
    };
    assert_eq!(compare(&[painted], &[], Some(&["a".into()])), Ok(()));
}

#[test]
fn source_id_hashing_preserves_large_inventory_and_first_geometry_error() {
    let sources: Vec<_> = (0..4096)
        .map(|i| source(&format!("long-shared-prefix:source:page:7:{i:06}")))
        .collect();
    for reversed in [false, true] {
        let mut ordered = sources.clone();
        if reversed {
            ordered.reverse();
        }
        assert_eq!(compare(&ordered, &[], None), Ok(()));
        for index in [0, 31, 1024, 4095] {
            let mut duplicate = ordered.clone();
            duplicate.push(ordered[index].clone());
            assert!(
                compare(&duplicate, &[], None)
                    .unwrap_err()
                    .starts_with("duplicate or empty")
            );
            let mut malformed = duplicate;
            malformed[index].shape = Shape::Line {
                start: Point::new(f64::INFINITY, 0.),
                end: Point::new(10., 0.),
            };
            assert_eq!(
                compare(&malformed, &[], None).unwrap_err(),
                format!("invalid geometry at source {}", ordered[index].id)
            );
        }
    }
}
