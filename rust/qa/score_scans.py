"""Score a sealed native Rust replay against an independently marked source suite."""
from argparse import ArgumentParser
from collections import Counter, defaultdict
from hashlib import sha256
import json
from math import isfinite
from pathlib import Path
import re
from statistics import mean

from score_connectivity import score_connectivity
from score_material import (box_polygon, compare_regions, coverage, duplicate_regions,
                            placed_material, point, region, score_walls, union_area)
from score_openings import clearance_polygon, score_openings


FROZEN_RESERVED = {"LC03", "LC04", "LC13"}
SAFE_LABEL = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*")
FILES = ("scan.json", "placement.json", "connections.json")
WALL_ROLES = ("exterior", "interior", "unclassified")
SOURCE_COLLECTIONS = ("walls", "clearAreas", "openings", "joins", "perimeters")


def read_json(path):
    return json.loads(path.read_bytes())


def write_report(path, report):
    with path.open("x", encoding="utf-8", newline="\n") as handle:
        json.dump(report, handle, indent=2, ensure_ascii=False, allow_nan=False)
        handle.write("\n")


def read_bound(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"saved {path.name} hash changed for {path.parent.parent.name}/{path.parent.name}")
    return json.loads(data)


def labels(value):
    if not isinstance(value, str) or not SAFE_LABEL.fullmatch(value):
        raise ValueError(f"invalid case or role label {value!r}")
    if FROZEN_RESERVED.intersection(re.split(r"[-_.]", value.upper())):
        raise ValueError(f"reserved case {value} is excluded")
    return value


def keyed(rows, key):
    result = {}
    for row in rows:
        value = row[key]
        if value in result:
            raise ValueError(f"duplicate {key} {value!r}")
        result[value] = row
    return result


def replay_binding(capture, cases):
    data = read_json(capture / "capture.json")
    if data["status"] != "PASS" or data["reservedOpened"] is not False or data["errors"]:
        raise ValueError("a successful replay with a clean scope record is required")
    if type(data["rounds"]) is not int or data["rounds"] < 1:
        raise ValueError("capture must record at least one completed round")
    records = keyed([dict(r, key=(r["input"], r["role"], r["round"]))
                     for r in data["executionRecords"]], "key")
    roles = {labels(role) for _, role, _ in records}
    if len(roles) != 2 or "candidate" not in roles:
        raise ValueError("capture needs one baseline role and one candidate role")
    baseline = next(iter(roles - {"candidate"}))
    for name, case in cases.items():
        labels(name)
        spec = data["inputs"][name]
        if case["sourceSha256"] != spec["sha256"]:
            raise ValueError(f"source marks do not bind to the captured PDF for {name}")
        # The scorer uses saved outputs. It must never resolve or open a PDF.
        if FROZEN_RESERVED.intersection(re.split(r"[\\/_. -]", spec["path"].upper())):
            raise ValueError(f"reserved source recorded for {name}")
        for role in roles:
            digests = data["hashes"][f"{name}/{role}"]
            for round_id in range(1, data["rounds"] + 1):
                record = records[(name, role, round_id)]
                if (record["exitCode"] != 0 or record["timeout"]
                        or any(record["files"].get(f) != digests[f] for f in FILES)):
                    raise ValueError(f"scored exports differ by replay round for {name}/{role}")
                round_folder = capture / f"round-{round_id:02d}"
                # Compact captures retain the later-run digests and one export tree.
                if round_id != 1 and round_folder.exists():
                    folder = round_folder / name / role
                    for file in FILES:
                        with (folder / file).open("rb") as handle:
                            digest = sha256()
                            for chunk in iter(lambda: handle.read(1 << 20), b""):
                                digest.update(chunk)
                        if digest.hexdigest() != digests[file]:
                            raise ValueError(f"saved {file} hash changed for {name}/{role} round {round_id}")
    return data, (baseline, "candidate")


def page_exports(capture, replay, case, role, page_numbers):
    folder = capture / "round-01" / case / role
    digests = replay["hashes"][f"{case}/{role}"]
    raw, placed, graphs = (
        keyed(read_bound(folder / name, digests[name])["pages"], "pageNumber") for name in FILES
    )
    if raw.keys() != placed.keys() or raw.keys() != graphs.keys():
        raise ValueError("scan, placement and graph pages disagree")
    for page in page_numbers:
        if placed[page]["exteriorConnections"] != graphs[page]:
            raise ValueError("placement and connection exports disagree")
        if any(raw[page][k] != placed[page][k] for k in ("width", "height")):
            raise ValueError("scan and placement coordinate frames disagree")
        yield page, raw[page], placed[page], graphs[page]


def ratio(n, d):
    return n / d if d else None


def guard_marks(openings, area_epsilon):
    for mark in openings:
        if (poly := clearance_polygon(mark)) is not None:
            yield dict(id=mark["id"], polygon=poly,
                       comparisonAreaTolerance=mark.get("clearToleranceArea", area_epsilon))


def wall_totals(walls):
    return {
        key: dict(marked=len(rows),
                  equivalentReadyLength=sum(w["equivalentReadyLength"] for w in rows),
                  sourceLength=sum(w["sourceLength"] for w in rows),
                  coverageFraction=ratio(sum(w["equivalentReadyLength"] for w in rows),
                                         sum(w["sourceLength"] for w in rows)))
        for key in ("all", *WALL_ROLES)
        for rows in [[w for w in walls.values() if key == "all" or w["role"] == key]]
    }


def check_page_frame(marks, width, height):
    """Do not award a clear area or an empty guard outside the captured page."""
    if not all(isfinite(v) and v > 0. for v in (width, height)):
        raise ValueError("invalid page dimensions")

    def check(mark, points):
        for x, y in map(point, points):
            if not (-1e-6 <= x <= width+1e-6 and -1e-6 <= y <= height+1e-6):
                raise ValueError(f"source mark {mark['id']} outside the captured page")

    for family in SOURCE_COLLECTIONS:
        for mark in marks.get(family, ()):
            if "box" in mark:
                check(mark, box_polygon(mark["box"]))
            if "polygon" in mark:
                check(mark, mark["polygon"])
            if family == "openings":
                if "start" in mark:
                    check(mark, (mark["start"], mark["end"]))
                check(mark, clearance_polygon(mark) or ())
            if family == "walls" and isinstance(mark.get("axis"), (tuple, list)):
                check(mark, mark["axis"])
            if family == "joins":
                for arm in mark.get("arms", ()):
                    check(mark, (arm["start"], arm["end"]))


def score_page(raw, placement, graph, marks, area_epsilon):
    wall_marks = marks.get("walls", ())
    clear_marks = marks.get("clearAreas", ())
    opening_marks = marks.get("openings", ())
    for rows in (wall_marks, clear_marks, opening_marks, marks.get("joins", ()), marks.get("perimeters", ())):
        keyed(rows, "id")
    if any(w.get("role", "unclassified") not in WALL_ROLES for w in wall_marks):
        raise ValueError("unknown wall mark role")
    if "pageSize" in marks and list(marks["pageSize"]) != [placement["width"], placement["height"]]:
        raise ValueError("annotation page size differs from placement export")
    if "width" in placement or "height" in placement:
        check_page_frame(marks, placement["width"], placement["height"])
    solids, strips = placed_material(placement)
    duplicates = duplicate_regions(strips)
    walls = score_walls(wall_marks, solids)
    clear = {}
    for mark in clear_marks:
        m = coverage(region(mark), solids)
        clear[mark["id"]] = dict(**m, clear=m["unionArea"] <= area_epsilon)
    opening_marks = [dict(clearToleranceArea=area_epsilon) | row for row in opening_marks]
    openings = score_openings(opening_marks, placement["openings"], solids, coverage=coverage)
    topology = score_connectivity(graph, joins=marks.get("joins", ()),
                                  perimeters=marks.get("perimeters", ()), openings=opening_marks,
                                  opening_observations=raw["openings"])
    return dict(
        route=(raw.get("pdfInput") or {}).get("route", "unknown"),
        walls=dict(byRole=wall_totals(walls), items=walls),
        falsePlacement=dict(
            scope="marked_clear_areas_and_parallel_body_overlap",
            clearAreas=clear,
            clearCount=sum(row["clear"] for row in clear.values()),
            markedClearCount=len(clear),
            duplicateArea=union_area([p for _, p in duplicates]),
            duplicateWallPairs=sorted({pair for pair, _ in duplicates}),
        ),
        openings=openings,
        connectivity=topology,
    ), solids, duplicates


def topology_changes(old, new):
    losses = []
    for key, passing in (("joins", {"connected", "correctly_disconnected"}),
                         ("perimeters", {"closed"}), ("thresholds", {"matched"})):
        for name, before in old[key].items():
            after = new[key][name]["status"]
            if before["status"] in passing and after != before["status"]:
                losses.append(dict(markType=key, markId=name, previous=before["status"], current=after))

    def counts(result):
        count = Counter()
        for item in result["falseConnections"]:
            count[(item["markType"], item["markId"], item["reason"])] += item.get("count", 1)
        return count

    additions = [dict(markType=k, markId=i, reason=r, count=n)
                 for (k, i, r), n in sorted((counts(new) - counts(old)).items())]
    return losses, additions


def releases(marks, old, new, area_epsilon, page_size):
    before, solids_before, duplicates_before = old
    after, solids_after, duplicates_after = new
    blocked = compare_regions(guard_marks(marks.get("openings", ()), area_epsilon),
                              solids_before, solids_after, area_epsilon)
    false_wall = compare_regions(marks.get("clearAreas", ()), solids_before, solids_after, area_epsilon)
    lost_wall = compare_regions(marks.get("walls", ()), solids_before, solids_after, area_epsilon, loss=True)
    loss, false_graph = topology_changes(before["connectivity"], after["connectivity"])
    duplicate = compare_regions([dict(id="page", box=[0., 0., *page_size])],
                                duplicates_before, duplicates_after, area_epsilon).get("page", 0.)
    before_openings, after_openings = (keyed(item["openings"]["items"], "id")
                                       for item in (before, after))
    lost_openings = [name for name, old_item in before_openings.items()
                     if old_item["status"] == "correct" and after_openings[name]["status"] != "correct"]
    # Jamb geometry is measured even if the guard is absent or was already
    # blocked. Keep the original clearance-aware gate and its null semantics.
    lost_jambs = [name for name, item in before_openings.items()
                  if item["typeCorrect"] and item["bothJambsMatched"]
                  and not (after_openings[name]["typeCorrect"] and after_openings[name]["bothJambsMatched"])]
    opening_duplicates = {name: increase
                          for name, item in after_openings.items()
                          if (increase := len(item.get("duplicatePredictionIds", ()))
                              - len(before_openings[name].get("duplicatePredictionIds", ()))) > 0}
    old_conflicts = before["openings"].get("conflictingKindsByMark", {})
    new_conflicts = {name: delta for name, ids in after["openings"].get("conflictingKindsByMark", {}).items()
                     if (delta := len(ids) - len(old_conflicts.get(name, ()))) > 0}
    return dict(newBlockedOpeningArea=blocked, newClearAreaIntrusion=false_wall,
                lostPlacedWallArea=lost_wall, newDuplicateArea=duplicate,
                newDuplicateOpenings=opening_duplicates, lostCorrectOpenings=lost_openings,
                newConflictingOpeningKinds=new_conflicts,
                lostTypedJambMatches=lost_jambs,
                lostConnections=loss, newFalseConnections=false_graph)


def measures(row):
    walls = row["walls"]["byRole"]
    placement = row["falsePlacement"]
    openings = row["openings"]["summary"]
    topo = row["connectivity"]

    def status_share(key, status):
        scored = [v["status"] for v in topo[key].values()
                  if v["status"] not in {"unscored", "probe_only"}]
        return ratio(scored.count(status), len(scored))

    return dict(
        exteriorWallCoverage=walls["exterior"]["coverageFraction"],
        interiorWallCoverage=walls["interior"]["coverageFraction"],
        sampledWallCoverage=walls["all"]["coverageFraction"],
        clearAreaPassRate=ratio(placement["clearCount"], placement["markedClearCount"]),
        usableOpeningRateForClearanceReviewedMarks=ratio(openings["usable"], openings["scoredClear"]),
        typeAndJambMatchRate=ratio(openings["typeAndJambsMatched"], openings["marked"]),
        apertureClearanceRate=ratio(openings["clear"], openings["scoredClear"]),
        verifiedJoinRate=ratio(topo["summary"]["verifiedJoins"], topo["summary"]["assessedJoins"]),
        closedPerimeterRate=status_share("perimeters", "closed"),
    )


def macro(rows):
    values = defaultdict(list)
    for row in rows:
        for key, value in row.items():
            if value is not None:
                values[key].append(value)
            else:
                values[key]
    return {key: dict(value=mean(items) if items else None, samples=len(items))
            for key, items in values.items()}


def summarize(results, roles):
    grouped_projects = defaultdict(list)
    project_routes = defaultdict(lambda: defaultdict(list))
    for case in results.values():
        if case.get("variantOf"):
            continue
        project = case["project"]
        for page in case["pages"].values():
            for role in roles:
                data = page[role]
                grouped_projects[(project, role)].append(measures(data))
                project_routes[(data["route"], role)][project].append(measures(data))
    projects, routes, overall = defaultdict(dict), defaultdict(dict), {}
    for (project, role), rows in grouped_projects.items():
        projects[project][role] = macro(rows)
    for (route, role), projects_in_route in project_routes.items():
        routes[route][role] = macro({k: v["value"] for k, v in macro(rows).items()}
                                    for rows in projects_in_route.values())
    for role in roles:
        overall[role] = macro({k: v["value"] for k, v in data[role].items()}
                              for data in projects.values() if role in data)
    return dict(projects=dict(projects), pdfRoutes=dict(routes), projectWeighted=overall)


def compare(capture, suite):
    capture = Path(capture)
    cases = keyed(suite["cases"], "id")
    if not cases:
        raise ValueError("source suite has no cases")
    area_epsilon = suite.get("areaEpsilon", .008)
    if not isfinite(area_epsilon) or area_epsilon <= 0:
        raise ValueError("areaEpsilon must be a positive finite drawing area")
    replay, roles = replay_binding(capture, cases)
    results, regressions = {}, []
    for name, case in cases.items():
        try:
            pages = keyed(case["pages"], "pageNumber")
            if not pages:
                raise ValueError("case has no annotated pages")
            for number, marks in pages.items():
                if type(number) is not int or number < 1:
                    raise ValueError("annotation pageNumber must be a positive integer")
                if not any(marks.get(key) for key in SOURCE_COLLECTIONS):
                    raise ValueError(f"page {number} has no source annotations")
            variant = case.get("variantOf")
            if variant and (variant == name or cases[variant].get("variantOf")
                            or cases[variant]["project"] != case["project"]):
                raise ValueError("variant must point to a canonical case in the same project")
            rows = [list(page_exports(capture, replay, name, role, pages)) for role in roles]
            for role, exports in zip(roles, rows, strict=True):
                if [row[0] for row in exports] != list(pages):
                    raise ValueError(f"{role} exports do not cover the declared annotated pages")
            result = dict(project=case["project"], variantOf=variant,
                          scope=case.get("scope", "marked_source_regions"), pages={})
            for baseline, candidate in zip(*rows, strict=True):
                page, raw, placement, graph = baseline
                if candidate[0] != page:
                    raise ValueError("paired page order differs")
                if any(placement[k] != candidate[2][k] for k in ("width", "height")):
                    raise ValueError("baseline and candidate coordinate frames disagree")
                scored_old = score_page(raw, placement, graph, pages[page], area_epsilon)
                scored_new = score_page(*candidate[1:], pages[page], area_epsilon)
                for role, scored in zip(roles, (scored_old, scored_new), strict=True):
                    # A box-only join probe or unavailable graph is not a measured
                    # source control. Partial suites remain valid, but each page
                    # needs at least one assessed metric in both compared results.
                    if not any(value is not None for value in measures(scored[0]).values()):
                        raise ValueError(f"page {page} has no assessed source measurements for {role}")
                gates = releases(pages[page], scored_old, scored_new, area_epsilon,
                                 (placement["width"], placement["height"]))
                triggered = sorted(key for key, value in gates.items() if value)
                if triggered:
                    regressions.append(dict(case=name, page=page, triggered=triggered))
                result["pages"][str(page)] = dict(zip(roles, (scored_old[0], scored_new[0]), strict=True),
                                                  regressionChecks=gates)
            results[name] = result
        except (KeyError, TypeError, ValueError, OSError) as exc:
            raise ValueError(f"{name}: {exc}") from exc
    return dict(
        schema="openplantrace.qa.source-scores.v1",
        sourceBindings=suite.get("sourceBindings", []),
        baselineScannerSha256=replay["baselineScannerSha256"],
        candidateScannerSha256=replay["scannerSha256"],
        rounds=replay["rounds"],
        baselineRole=roles[0],
        candidateRole=roles[1],
        policy=dict(areaEpsilon=area_epsilon, coordinateSpace="native_pdf_points",
                    aggregation="equally_weighted_canonical_projects_and_scored_pages",
                    sourceScope="only_annotated_regions_and_explicit_perimeter_contracts"),
        cases=results,
        **summarize(results, roles),
        releaseGate=dict(status="regression" if regressions else "pass", regressions=regressions),
    )


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("source_suite", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--require-nonregression", action="store_true",
                        help="exit with status 1 after writing a report with a triggered release gate")
    opts = parser.parse_args()
    report = compare(opts.capture, read_json(opts.source_suite))
    write_report(opts.output, report)
    print(f"Scored {len(report['cases'])} cases. Release gate {report['releaseGate']['status']}.")
    if opts.require_nonregression and report["releaseGate"]["status"] != "pass":
        raise SystemExit(1)


if __name__ == "__main__":
    main()
