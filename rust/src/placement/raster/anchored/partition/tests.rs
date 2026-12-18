use super::*;

fn rail(v: bool, c: f64, lo: f64, hi: f64) -> Rail {
    Rail { v, c, lo, hi }
}
fn piece(id: usize, axis: Rail, trace: bool) -> Part {
    Part {
        id,
        axis,
        width: 10.,
        trace,
        dark: false,
        dense: false,
    }
}

#[test]
fn unequal_returns_recover_in_both_orientations() {
    let mut left = piece(0, rail(true, 100., 10., 80.), false);
    let mut right = piece(1, rail(true, 300., 10., 82.), false);
    right.width = 10.5;
    let mut group = [
        piece(2, rail(false, 85., 102., 218.), false),
        piece(3, rail(false, 85., 227., 260.), false),
        piece(4, rail(false, 85., 264., 297.), false),
    ];
    let mut lines = [
        ("inner", rail(false, 80., 105., 299.)),
        ("elbow", rail(false, 90., 95., 218.)),
        ("other", rail(false, 90., 264., 305.)),
    ];
    let expected = bay(left, right, &group, &lines, 0.5, 1.).unwrap();
    for p in group.iter_mut().chain([&mut left, &mut right]) {
        p.axis = reflect(p.axis);
    }
    for (_, r) in &mut lines {
        *r = reflect(*r);
    }
    assert!(
        bay(right, left, &group, &lines, 0.5, -1.).is_none(),
        "reference side changed"
    );
    for p in group.iter_mut().chain([&mut left, &mut right]) {
        p.axis = reflect(p.axis);
    }
    for (_, r) in &mut lines {
        *r = reflect(*r);
    }
    let restored = bay(left, right, &group, &lines, 0.5, 1.).unwrap();
    assert_eq!(restored.support, expected.support);
    assert_eq!(restored.pieces.len(), expected.pieces.len());
    for (a, b) in restored.pieces.iter().zip(expected.pieces) {
        assert_eq!(
            (a.id, a.axis.lo, a.axis.hi, a.axis.c, a.width),
            (b.id, b.axis.lo, b.axis.hi, b.axis.c, b.width)
        );
    }
}

#[test]
fn bay_keeps_observed_spans_and_clearance_at_free_ends() {
    let a = piece(0, rail(true, 100., 10., 80.), false);
    let b = piece(1, rail(true, 300., 10., 80.), false);
    let group = [
        piece(2, rail(false, 85., 102., 218.), false),
        piece(3, rail(false, 85., 227., 260.), false),
        piece(4, rail(false, 85., 264., 297.), false),
    ];
    let lines = [
        ("inner", rail(false, 80., 105., 295.)),
        ("elbow", rail(false, 90., 95., 218.)),
        ("other", rail(false, 90., 264., 305.)),
    ];
    let proof = bay(a, b, &group, &lines, 0.5, 1.).unwrap();
    let g = &proof.pieces;
    assert_eq!(g.len(), 5);
    assert_eq!((g[0].axis.lo, g[2].axis.hi), (105., 295.));
    assert_eq!((g[3].axis.lo, g[4].axis.lo), (20., 20.));
    assert_eq!(g[1].axis.lo - g[0].axis.hi, 9.);
    assert!(
        bay(a, b, &group, &lines[1..], 0.5, 1.).is_none(),
        "no continuous edge"
    );
    assert!(
        bay(a, b, &group, &lines[..2], 0.5, 1.).is_none(),
        "missing right elbow"
    );
    let mut opening = group;
    opening[0].axis.hi -= 15.;
    assert!(
        bay(a, b, &opening, &lines, 0.5, 1.).is_none(),
        "unobserved material"
    );
    let mut double = group;
    double[2].axis.lo -= 8.;
    assert!(
        bay(a, b, &double, &lines, 0.5, 1.).is_none(),
        "duplicate overlap"
    );
    let mut unmatched = b;
    unmatched.axis.lo += 3.;
    assert!(
        bay(a, unmatched, &group, &lines, 0.5, 1.).is_none(),
        "unrelated return"
    );
}

#[test]
fn trace_requires_complete_face_pair_and_both_returns() {
    let g = [
        piece(0, rail(false, 100., 0., 100.), false),
        piece(1, rail(false, 100., 100., 170.), true),
        piece(2, rail(false, 100.5, 170., 240.), false),
    ];
    let lines = [
        ("face", rail(false, 95., 96., 240.)),
        ("opposite", rail(false, 105., 98., 240.)),
        ("outer", rail(true, -4., 80., 170.)),
        ("inner", rail(true, 6., 105., 170.)),
        ("outer2", rail(true, 244., 0., 120.)),
        ("inner2", rail(true, 234., 0., 95.)),
    ];
    let proof = divider(g, &lines, 0.5).unwrap();
    assert!(
        proof
            .pieces
            .iter()
            .all(|p| p.axis.c == 100.25 && p.width == 9.5)
    );
    assert_eq!(proof.pieces[0].axis.lo, 6.);
    assert_eq!(proof.pieces[2].axis.hi, 234.);
    for i in 0..lines.len() {
        let mut l = lines.to_vec();
        l.remove(i);
        assert!(divider(g, &l, 0.5).is_none(), "missing witness {i}");
    }
    let mut broken = lines;
    broken[1].1.lo += 3.;
    assert!(divider(g, &broken, 0.5).is_none(), "unsupported beginning");
    let mut gap = g;
    gap[1].axis.hi -= 0.1;
    assert!(divider(gap, &lines, 0.5).is_none(), "real break before end");
}
#[test]
fn timber_needs_window_and_return_proof_and_keeps_both_breaks() {
    let side = [
        piece(0, rail(true, 100., 105., 145.), false),
        piece(1, rail(true, 100., 171., 211.), false),
    ];
    let arm = [
        piece(2, rail(false, 100., 105., 160.), false),
        piece(3, rail(false, 100., 163., 203.), false),
    ];
    let lines = [
        ("side", rail(true, 95., 104., 211.)),
        ("back", rail(false, 95., 105., 203.)),
        ("sash", rail(true, 98., 145., 171.)),
        ("sash2", rail(true, 102., 148., 168.)),
        ("turn", rail(true, 95., 10., 95.)),
        ("turn2", rail(true, 105., 50., 95.)),
        ("stop", rail(false, 210., 105., 180.)),
    ];
    let proof = timber(side, arm, &lines, 0.25).unwrap();
    let g = proof.pieces;
    assert!(g[0].axis.hi < 145. && g[1].axis.lo > 171.);
    assert_eq!(g[1].axis.hi, 210.);
    assert_eq!(g[3].axis.lo - g[2].axis.hi, 3.);
    for (along, across) in [(true, false), (false, true), (true, true)] {
        let mirrored = |mut p: Part| {
            p.axis = p.axis.mirrored(true, along, across);
            p
        };
        let mut a = side.map(mirrored);
        let mut b = arm.map(mirrored);
        if along {
            a.swap(0, 1);
        }
        if across {
            b.swap(0, 1);
        }
        let reflected = lines.map(|(id, r)| (id, r.mirrored(true, along, across)));
        let out = timber(a, b, &reflected, 0.25).unwrap();
        for (&actual, expected) in out.pieces.iter().zip(&g) {
            let restored = mirrored(actual);
            assert_eq!(
                (
                    restored.id,
                    restored.axis.lo,
                    restored.axis.hi,
                    restored.axis.c
                ),
                (
                    expected.id,
                    expected.axis.lo,
                    expected.axis.hi,
                    expected.axis.c
                )
            );
        }
    }
    for i in 0..lines.len() {
        let mut partial = lines.to_vec();
        partial.remove(i);
        assert!(
            timber(side, arm, &partial, 0.25).is_none(),
            "missing witness {i}"
        );
    }
    let mut offset = arm;
    offset[1].axis.lo += 5.;
    assert!(
        timber(side, offset, &lines, 0.25).is_none(),
        "unbounded gap"
    );
    let mut offset = lines;
    offset[3].1.lo -= 2.;
    assert!(
        timber(side, arm, &offset, 0.25).is_none(),
        "off-center stroke"
    );
}
