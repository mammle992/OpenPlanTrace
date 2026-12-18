"""Exercise source-gate evidence requirements through sealed synthetic captures."""

from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from score_scans import compare


class EvidenceGateTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory(prefix="opt-score-gate-")
        self.addCleanup(self.temp.cleanup)
        self.capture = Path(self.temp.name)
        self.graph = dict(pageNumber=1, nodes=[], edges=[], boundaryCandidates=[], uncertainGaps=[])
        self.raw = dict(pageNumber=1, width=20., height=10., openings=[],
                        pdfInput=dict(route="Vector"))
        self.placement = dict(pageNumber=1, width=20., height=10., barriers=[], openings=[],
                              cornerJunctions=[], exteriorConnections=self.graph)
        self.suite = dict(cases=[dict(id="synthetic", project="authored-test",
                                     sourceSha256="a" * 64, pages=[dict(
                                         pageNumber=1,
                                         clearAreas=[dict(id="empty", box=[1, 1, 5, 5])])])])
        self.exports = {
            role: {"scan.json": dict(pages=[deepcopy(self.raw)]),
                   "placement.json": dict(pages=[deepcopy(self.placement)]),
                   "connections.json": dict(pages=[deepcopy(self.graph)])}
            for role in ("baseline", "candidate")
        }

    def seal(self):
        replay = dict(status="PASS", reservedOpened=False, errors=[], rounds=1,
                      inputs={"synthetic": dict(path="synthetic-source.pdf", sha256="a" * 64)},
                      hashes={}, executionRecords=[], baselineScannerSha256="b" * 64,
                      scannerSha256="c" * 64)
        for role, packets in self.exports.items():
            folder = self.capture / "round-01" / "synthetic" / role
            folder.mkdir(parents=True, exist_ok=True)
            digests = {}
            for name, packet in packets.items():
                data = json.dumps(packet, allow_nan=False).encode("utf-8")
                (folder / name).write_bytes(data)
                digests[name] = sha256(data).hexdigest()
            replay["hashes"][f"synthetic/{role}"] = digests
            replay["executionRecords"].append(dict(input="synthetic", role=role, round=1,
                                                   exitCode=0, timeout=False, files=digests))
        (self.capture / "capture.json").write_text(json.dumps(replay), encoding="utf-8")

    def score(self):
        self.seal()
        return compare(self.capture, self.suite)

    def test_annotated_clear_only_scope_passes_with_other_metrics_unscored(self):
        report = self.score()
        self.assertEqual(report["releaseGate"]["status"], "pass")
        metrics = report["projectWeighted"]["candidate"]
        self.assertEqual(metrics["clearAreaPassRate"], dict(value=1., samples=1))
        self.assertEqual(metrics["sampledWallCoverage"], dict(value=None, samples=0))
        self.assertEqual(metrics["typeAndJambMatchRate"], dict(value=None, samples=0))

    def test_measured_zero_is_evidence_even_when_both_builds_miss_wall(self):
        self.suite["cases"][0]["pages"] = [dict(
            pageNumber=1, walls=[dict(id="missing-wall", box=[1, 1, 10, 2], role="interior")])]
        report = self.score()
        self.assertEqual(report["releaseGate"]["status"], "pass")
        self.assertEqual(report["projectWeighted"]["candidate"]["sampledWallCoverage"],
                         dict(value=0., samples=1))

    def test_opening_only_scope_keeps_unmeasured_clearance_null(self):
        self.suite["cases"][0]["pages"] = [dict(
            pageNumber=1, openings=[dict(id="door", kind="Door", start=[2, 2], end=[8, 2])])]
        report = self.score()
        self.assertEqual(report["releaseGate"]["status"], "pass")
        metrics = report["projectWeighted"]["candidate"]
        self.assertEqual(metrics["typeAndJambMatchRate"], dict(value=0., samples=1))
        self.assertEqual(metrics["apertureClearanceRate"], dict(value=None, samples=0))

    def test_new_material_in_reviewed_clear_area_still_fails_nonregression(self):
        self.exports["candidate"]["placement.json"]["pages"][0]["barriers"] = [dict(
            wallId="false-wall", thicknessKnown=True, thickness=1.,
            spans=[dict(start=[2, 2], end=[4, 2])])]
        report = self.score()
        self.assertEqual(report["releaseGate"]["status"], "regression")
        changes = report["cases"]["synthetic"]["pages"]["1"]["regressionChecks"]
        self.assertEqual(changes["newClearAreaIntrusion"], {"empty": 2.})

    def test_lost_typed_jambs_fail_even_with_unmeasured_or_blocked_clearance(self):
        door = dict(id="door", kind="Door", start=[2, 2], end=[8, 2])
        for guard in (None, [3, 1, 7, 3]):
            with self.subTest(guard=guard):
                self.suite["cases"][0]["pages"] = [dict(
                    pageNumber=1, openings=[dict(door, guard=guard) if guard else door])]
                for role, files in self.exports.items():
                    placement = files["placement.json"]["pages"][0]
                    placement["barriers"] = [dict(wallId="blocked", thicknessKnown=True, thickness=1.,
                                                  spans=[dict(start=[3, 2], end=[5, 2])])]
                    if role == "baseline":
                        for key in ("scan.json", "placement.json"):
                            files[key]["pages"][0]["openings"] = [dict(door, id="detected")]
                report = self.score()
                self.assertEqual(report["releaseGate"]["status"], "regression")
                page = report["cases"]["synthetic"]["pages"]["1"]
                self.assertEqual(page["regressionChecks"]["lostTypedJambMatches"], ["door"])
                self.assertEqual(page["baseline"]["openings"]["items"][0]["status"],
                                 "blocked" if guard else "clearance_unmeasured")
                self.assertEqual(page["regressionChecks"]["lostCorrectOpenings"], [])
                if guard is None:
                    self.assertIsNone(report["projectWeighted"]["candidate"]["apertureClearanceRate"]["value"])

    def test_competing_kind_on_one_wall_is_not_hidden_by_a_correct_match(self):
        door = dict(id="door", kind="Door", start=[2, 2], end=[8, 2])
        self.suite["cases"][0]["pages"] = [dict(pageNumber=1, openings=[door])]
        observed = dict(door, id="winner", hostWallIds=["w"])
        for host, start, status in [("w", 7.9, "regression"), ("other", 7.9, "pass"),
                                    ("w", 4., "pass")]:
            with self.subTest(host=host, start=start):
                conflict = dict(id="extra", kind="Window", hostWallId=host, start=[start, 2], end=[2, 2])
                for role, files in self.exports.items():
                    for name in ("scan.json", "placement.json"):
                        files[name]["pages"][0]["openings"] = ([observed] if role == "baseline"
                                                                else [conflict, observed])
                report = self.score()
                self.assertEqual(report["releaseGate"]["status"], status)
                page = report["cases"]["synthetic"]["pages"]["1"]
                self.assertEqual(page["candidate"]["openings"]["summary"]["typeAndJambsMatched"], 1)
                self.assertEqual(page["regressionChecks"]["newConflictingOpeningKinds"],
                                 {"door": 1} if status == "regression" else {})

    def test_only_physical_ready_corner_material_can_intrude(self):
        self.suite["cases"][0]["pages"][0]["clearAreas"][0]["box"] = [5.2, 4.2, 5.8, 4.8]
        placement = self.exports["candidate"]["placement.json"]["pages"][0]
        placement["barriers"] = [dict(wallId=wall, thicknessKnown=True, thickness=2.,
                                      requiresReview=False, spans=[dict(start=a, end=b)])
                                 for wall, a, b in (("h", [1, 5], [5, 5]), ("v", [5, 5], [5, 9]))]
        corner = dict(id="c", wallIds=["h", "v"], requiresReview=False,
                      polygon=[[5, 4], [6, 4], [6, 5], [5, 5]])
        placement["cornerJunctions"] = [corner]
        report = self.score()
        self.assertEqual(report["releaseGate"]["status"], "regression")
        checks = report["cases"]["synthetic"]["pages"]["1"]["regressionChecks"]
        self.assertAlmostEqual(checks["newClearAreaIntrusion"]["empty"], .36)
        for patch in (dict(requiresReview=True), dict(materialAdded=False),
                      dict(wallIds=[]), dict(wallIds=["h", "unknown"])):
            with self.subTest(patch=patch):
                placement["cornerJunctions"] = [corner | patch]
                self.assertEqual(self.score()["releaseGate"]["status"], "pass")
        placement["cornerJunctions"] = [corner]
        placement["barriers"][1]["requiresReview"] = True
        self.assertEqual(self.score()["releaseGate"]["status"], "pass")

    def test_off_sheet_source_marks_and_changed_page_frames_fail(self):
        for mark in (dict(clearAreas=[dict(id="off", box=[30, 20, 40, 30])]),
                     dict(openings=[dict(id="door", kind="Door", start=[2, 2], end=[8, 2],
                                         guard=[30, 20, 40, 30])])):
            self.suite["cases"][0]["pages"] = [dict(pageNumber=1, **mark)]
            with self.assertRaisesRegex(ValueError, "outside the captured page"):
                self.score()
        self.suite["cases"][0]["pages"] = [dict(pageNumber=1, clearAreas=[dict(id="ok", box=[1, 1, 4, 4])])]
        for key in ("scan.json", "placement.json"):
            self.exports["candidate"][key]["pages"][0]["width"] *= 2.
        with self.assertRaisesRegex(ValueError, "baseline and candidate coordinate frames disagree"):
            self.score()

    def test_empty_case_pages_cannot_pass(self):
        self.suite["cases"][0]["pages"] = []
        with self.assertRaisesRegex(ValueError, "synthetic: case has no annotated pages"):
            self.score()

    def test_empty_and_unknown_annotation_collections_cannot_pass(self):
        for fields in ({}, dict(walls=[], clearAreas=[], openings=[], joins=[], perimeters=[]),
                       dict(wallz=[dict(id="typo", box=[1, 1, 5, 5])])):
            with self.subTest(fields=fields):
                self.suite["cases"][0]["pages"] = [dict(pageNumber=1, **fields)]
                with self.assertRaisesRegex(ValueError, "page 1 has no source annotations"):
                    self.score()

    def test_each_page_must_have_evidence_even_when_another_is_annotated(self):
        self.suite["cases"][0]["pages"].append(dict(pageNumber=2))
        with self.assertRaisesRegex(ValueError, "page 2 has no source annotations"):
            self.score()

    def test_box_only_join_probe_cannot_supply_a_passing_gate(self):
        self.suite["cases"][0]["pages"] = [dict(
            pageNumber=1, joins=[dict(id="probe", box=[1, 1, 5, 5])])]
        with self.assertRaisesRegex(ValueError, "no assessed source measurements for baseline"):
            self.score()

    def test_missing_declared_page_in_candidate_is_rejected(self):
        for packet in self.exports["candidate"].values():
            packet["pages"] = []
        with self.assertRaisesRegex(ValueError, "synthetic:"):
            self.score()

    def test_empty_export_iterators_cannot_hide_declared_pages(self):
        self.seal()
        with patch("score_scans.page_exports", return_value=iter(())):
            with self.assertRaisesRegex(ValueError, "exports do not cover the declared annotated pages"):
                compare(self.capture, self.suite)

    def test_invalid_page_numbers_are_rejected(self):
        for value in (0, -1, True, "1", 1.5):
            with self.subTest(pageNumber=value):
                self.suite["cases"][0]["pages"][0]["pageNumber"] = value
                with self.assertRaisesRegex(ValueError, "pageNumber must be a positive integer"):
                    self.score()


if __name__ == "__main__":
    unittest.main()
