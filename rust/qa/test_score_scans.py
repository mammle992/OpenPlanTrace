"""Regression checks for the source-scoring geometry and the comparison gate."""
import unittest

from score_material import box_polygon, compare_regions, coverage, duplicate_regions, score_walls
from score_openings import score_openings
from score_scans import releases


def box(left, top, right, bottom):
    return box_polygon((left, top, right, bottom))


def result(*, joins=None, perimeters=None, openings=(), false=()):
    return {
        "openings": {"items": openings},
        "connectivity": {
            "joins": joins or {}, "perimeters": perimeters or {}, "thresholds": {},
            "falseConnections": false,
        },
    }


class ScoringTests(unittest.TestCase):
    def test_half_width_and_partial_length_do_not_earn_full_credit(self):
        marks = [dict(id="outer", role="exterior", box=[0, 0, 10, 2])]
        material = [("right", box(0, 0, 5, 1)), ("duplicate", box(0, 0, 5, 1))]
        score = score_walls(marks, material)["outer"]
        self.assertEqual(score["sourceLength"], 10.)
        self.assertEqual(score["equivalentReadyLength"], 2.5)
        self.assertEqual(score["coverageFraction"], .25)
        self.assertEqual(score["excessStackedArea"], 5.)

    def test_union_handles_crossing_edges_and_nested_or_touching_material(self):
        mark = box(0, 0, 4, 4)
        material = [
            ("a", ((0, 0), (4, 0), (4, 4))),
            ("b", ((0, 0), (4, 0), (0, 4))),
            ("inside", box(1, 0, 2, 1)),
            ("tangent", box(4, 1, 5, 2)),
        ]
        scored = coverage(mark, material)
        self.assertAlmostEqual(scored["unionArea"], 12.)
        self.assertAlmostEqual(scored["excessStackedArea"], 5.)
        self.assertNotIn("tangent", scored["contributingOwners"])

    def test_parallel_duplicates_exclude_perpendicular_junctions(self):
        strips = [
            ("a", box(0, 0, 10, 1), (1., 0.)),
            ("b", box(2, .5, 9, 1.5), (1., 0.)),
            ("c", box(2, -1, 3, 3), (0., 1.)),
        ]
        duplicates = duplicate_regions(strips)
        self.assertEqual([x[0] for x in duplicates], ["a / b"])
        self.assertEqual(coverage(box(0, 0, 10, 2), duplicates)["unionArea"], 3.5)

    def test_gate_detects_shift_at_equal_score_and_a_new_false_bridge(self):
        bounds = [0, 0, 10, 1]
        before = [("a", box(1, 0, 5, 1))]
        after = [("b", box(4, 0, 8, 1))]
        marks = dict(walls=[dict(id="outer", box=bounds)],
                     openings=[dict(id="opening", kind="Door", box=[6, 0, 10, 1], guard=[6, 0, 10, 1])],
                     clearAreas=[])
        old = result(joins={"corner": {"status": "connected"}})
        new = result(joins={"corner": {"status": "open"}},
                     false=[dict(markType="threshold", markId="opening", reason="crossing")])
        delta = releases(marks, (old, before, []), (new, after, []), .008, (10, 4))
        self.assertEqual(delta["newBlockedOpeningArea"], {"opening": 2.})
        self.assertEqual(delta["lostPlacedWallArea"], {"outer": 3.})
        self.assertEqual(delta["lostConnections"][0]["markId"], "corner")
        self.assertEqual(delta["newFalseConnections"][0]["markId"], "opening")
        self.assertEqual(compare_regions(marks["walls"], before, before, .008), {})

    def test_clear_opening_needs_full_typed_jamb_match_once(self):
        marks = [dict(id="w", kind="Window", box=[2, 1, 12, 3], guard=[3, 1, 11, 3])]
        obs = lambda id, kind, a, b: dict(id=id, kind=kind, start=[a, 2], end=[b, 2])
        pane = obs("pane", "Window", 3, 7)
        full = obs("frame", "Window", 2, 12)
        report = score_openings(marks, [pane, full], [])
        self.assertEqual(report["summary"]["usable"], 1)
        self.assertEqual(report["duplicates"], {"w": ["pane"]})
        report = score_openings(marks, [obs("wrong", "Door", 2, 12)], [])
        self.assertEqual(report["summary"]["wrongType"], 1)
        self.assertEqual(report["summary"]["usable"], 0)
        report = score_openings(marks, [full], [("wall", box(4, 1, 6, 3))])
        self.assertEqual(report["summary"]["blocked"], 1)
        self.assertEqual(report["summary"]["usable"], 0)


if __name__ == "__main__":
    unittest.main()
