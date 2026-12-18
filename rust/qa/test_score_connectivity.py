"""Regression tests for source-verified graph scoring."""

import unittest

from score_connectivity import score_connectivity


def graph(points, segments, *, ring=False, asserted_area=None):
    """Assemble a finite connection export from explicit node incidences."""
    nodes, edges = [], []

    def position(p):
        return {"x": p[0], "y": p[1]}

    for i, point in enumerate(points):
        nodes.append({"id": f"n{i}", "position": position(point)})
    for i, segment in enumerate(segments):
        a, b, kind = segment[:3]
        flags = segment[3] if len(segment) > 3 else {}
        material = kind == "Wall"
        edges.append(dict(id=f"e{i}", startNodeId=f"n{a}", endNodeId=f"n{b}", kind=kind,
                          addsWallMaterial=False, contributesWallMaterial=material,
                          openingIds=[] if material else ["opening-1"]))
        edges[-1].update(flags)
    rings = []
    if ring:
        area = sum(x * b - a * y for (x, y), (a, b) in zip(points, points[1:] + points[:1]))
        rings.append(dict(id="ring", nodeIds=[f"n{i}" for i in range(len(points))],
                          edgeIds=[e["id"] for e in edges], polygon=list(map(position, points)),
                          areaDrawingUnitsSquared=abs(area) / 2 if asserted_area is None else asserted_area))
    return dict(nodes=nodes, edges=edges, boundaryCandidates=rings, uncertainGaps=[])


class ConnectivityTests(unittest.TestCase):
    def setUp(self):
        self.opening = dict(id="cut", kind="Door", start=[3, 0], end=[6, 0],
                            guard=[3.2, -.5, 5.8, .5])
        self.outline = dict(id="audit", polygon=[[0, 0], [10, 0], [10, 8], [0, 8]],
                            tolerance=.7, requiredOpeningIds=["cut"], exhaustive=True)
        self.vertices = [(0, 0), (3, 0), (6, 0), (10, 0), (10, 8), (0, 8)]
        self.segments = [(0, 1, "Wall"), (1, 2, "DoorThreshold"), (2, 3, "Wall"),
                         (3, 4, "Wall"), (4, 5, "Wall"), (5, 0, "Wall")]

    def score(self, export):
        return score_connectivity(export, perimeters=[self.outline], openings=[self.opening])

    def test_perimeter_requires_actual_cycle_and_graph_only_jamb_edge(self):
        correct = graph(self.vertices, self.segments, ring=True)
        score = self.score(correct)
        self.assertEqual(score["thresholds"]["cut"]["status"], "matched")
        self.assertEqual(score["perimeters"]["audit"]["status"], "closed")
        self.assertEqual(score["perimeters"]["audit"]["coverageFraction"], 1.)
        self.assertEqual(score["falseConnections"], [])
        correct["edges"][1]["contributesWallMaterial"] = True
        score = self.score(correct)
        self.assertEqual(score["perimeters"]["audit"]["status"], "unsupported")
        self.assertIn("threshold_adds_or_contributes_material",
                      {e["reason"] for e in score["falseConnections"]})

    def test_wall_edge_across_protected_cut_cannot_complete_perimeter(self):
        segments = self.segments.copy()
        segments[1] = (1, 2, "Wall")
        score = self.score(graph(self.vertices, segments, ring=True))
        self.assertEqual(score["thresholds"]["cut"]["status"], "false")
        self.assertEqual(score["perimeters"]["audit"]["status"], "unsupported")
        self.assertIn("non_threshold_crossing", {e["reason"] for e in score["falseConnections"]})
        self.assertEqual(score["perimeters"]["audit"]["uncoveredSourceSpans"],
                         [dict(start=[3., 0.], end=[6., 0.], length=3.)])

    def test_threshold_reference_must_exist_when_scanner_observations_are_bound(self):
        export = graph(self.vertices, self.segments, ring=True)
        score = score_connectivity(export, openings=[self.opening], opening_observations=[])
        self.assertEqual(score["thresholds"]["cut"]["status"], "false")
        self.assertEqual(score["falseConnections"][0]["reason"], "threshold_missing_native_opening")
        leaf = dict(id="opening-1", kind="Door", start=[5.8, .6], end=[3.2, .6])
        score = score_connectivity(export, openings=[self.opening], opening_observations=[leaf])
        self.assertEqual(score["thresholds"]["cut"]["status"], "matched")

    def test_same_native_id_does_not_certify_an_unrelated_cut_or_a_ring(self):
        native = dict(id="opening-1", kind="Door", start=[3, 0], end=[6, 0])
        export = graph(self.vertices, self.segments, ring=True)
        for patch in (dict(kind="Window"), dict(start=[30, 20], end=[36, 20]),
                      dict(start=[3, 20], end=[6, 20]), dict(start=[4, -1], end=[4, 1]),
                      dict(start=[3, 0], end=[3, 0]), dict(start=[3, 0], end=[3.1, 0])):
            with self.subTest(patch=patch):
                score = score_connectivity(export, openings=[self.opening], perimeters=[self.outline],
                                           opening_observations=[native | patch])
                self.assertEqual(score["thresholds"]["cut"]["status"], "false")
                self.assertEqual(score["perimeters"]["audit"]["status"], "unsupported")
        with self.assertRaisesRegex(ValueError, "native opening"):
            score_connectivity(export, openings=[self.opening], opening_observations=[native, native])
        export["edges"][1]["openingIds"] *= 2
        score = score_connectivity(export, openings=[self.opening], opening_observations=[native])
        self.assertEqual(score["falseConnections"][0]["reason"], "threshold_missing_unique_opening")

    def test_ring_with_correct_extents_cannot_cut_through_interior(self):
        points = self.vertices[:4] + [(10, 8), (5, 4), (0, 8)]
        segments = self.segments[:4] + [(4, 5, "Wall"), (5, 6, "Wall"), (6, 0, "Wall")]
        score = self.score(graph(points, segments, ring=True))
        self.assertEqual(score["perimeters"]["audit"]["status"], "unsupported")
        self.assertEqual(score["perimeters"]["audit"]["rejectedRings"][0]["reason"],
                         "ring_leaves_source_perimeter")

    def test_detached_ring_does_not_hide_near_complete_dwelling_gap(self):
        detached = graph([(20, 0), (24, 0), (24, 4), (20, 4)],
                         [(0, 1, "Wall"), (1, 2, "Wall"), (2, 3, "Wall"), (3, 0, "Wall")],
                         ring=True)
        points = self.vertices[:-1] + [(0, 8), (0, .3), (0, .2)]
        incomplete = graph(points, self.segments[:-1] + [(5, 6, "Wall"), (7, 0, "Wall")])
        for node in incomplete["nodes"]:
            node["id"] = "house:" + node["id"]
        for edge in incomplete["edges"]:
            for key in ("id", "startNodeId", "endNodeId"):
                edge[key] = "house:" + edge[key]
        detached["nodes"].extend(incomplete["nodes"])
        detached["edges"].extend(incomplete["edges"])
        score = self.score(detached)["perimeters"]["audit"]
        self.assertGreater(score["coverageFraction"], .99)
        self.assertEqual(score["status"], "open")
        self.assertEqual(score["unrelatedRingIds"], ["ring"])

    def test_partial_box_does_not_add_threshold_denominator(self):
        opening = dict(id="box-only", kind="Door", box=[3, -.5, 6, .5])
        outside = dict(id="other", kind="Door", box=[40, 0, 42, 1])
        score = score_connectivity(graph(self.vertices, self.segments), openings=[opening, outside])
        self.assertEqual(score["summary"]["assessedThresholds"], 0)
        self.assertEqual(score["thresholds"]["box-only"]["status"], "unscored")
        self.assertEqual(score["unscoredThresholdEdgeIds"], ["e1"])
        segments = self.segments.copy()
        segments[1] = (1, 2, "Wall")
        score = score_connectivity(graph(self.vertices, segments), openings=[opening, outside])
        self.assertEqual(score["summary"]["assessedThresholds"], 0)
        self.assertEqual(score["thresholds"]["box-only"]["status"], "false")
        self.assertEqual(score["thresholds"]["other"]["status"], "unscored")

    def test_join_needs_distinct_arms_with_local_graph_incidence(self):
        corner = dict(id="corner", box=[-.2, -.2, 4.2, 4.2],
                      arms=[dict(start=[0, 0], end=[3, 0], tolerance=.2),
                            dict(start=[0, 0], end=[0, 3], tolerance=.2)])
        points = [(0, 0), (4, 0), (0, 4), (.09, .09)]
        linked = score_connectivity(graph(points, [(1, 0, "Wall"), (0, 2, "Wall")]), joins=[corner])
        unlinked = score_connectivity(graph(points, [(1, 0, "Wall"), (3, 2, "Wall")]), joins=[corner])
        self.assertEqual(linked["joins"]["corner"]["status"], "connected")
        self.assertEqual(unlinked["joins"]["corner"]["status"], "open")
        corner["expected"] = "disconnected"
        false = score_connectivity(graph(points, [(1, 0, "Wall"), (0, 2, "Wall")]), joins=[corner])
        self.assertEqual(false["falseConnections"][0]["reason"], "forbidden_local_bridge")


if __name__ == "__main__":
    unittest.main()
