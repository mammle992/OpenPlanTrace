"""Score physical Door and Window openings against registered source marks."""

from dataclasses import dataclass
from math import hypot, isfinite


def _point(value):
    if isinstance(value, dict):
        value = (value["x"], value["y"])
    x, y = map(float, value)
    if not all(map(isfinite, (x, y))):
        raise ValueError("non-finite opening coordinate")
    return x, y


def _rectangle(box):
    left, top, right, bottom = map(float, box)
    if not all(map(isfinite, (left, top, right, bottom))) or left >= right or top >= bottom:
        raise ValueError("invalid opening box")
    return [(left, top), (right, top), (right, bottom), (left, bottom)]


def _polygon_area(polygon):
    origin = polygon[0]
    shifted = [(x - origin[0], y - origin[1]) for x, y in polygon]
    return 0.5 * abs(sum(x * v - y * u for (x, y), (u, v)
                         in zip(shifted, shifted[1:] + shifted[:1], strict=True)))


def _distance(a, b):
    return hypot(b[0] - a[0], b[1] - a[1])


def _unique_rows(rows, role):
    result = {}
    for row in rows:
        key = row["id"]
        if not isinstance(key, str) or not key or key in result:
            raise ValueError(f"missing or duplicate {role} opening ID {key!r}")
        result[key] = row
    return [result[key] for key in sorted(result)]


def _limit(mark, name, default, *, positive=False):
    value = float(mark.get(name, default))
    if not isfinite(value) or value < 0 or (positive and value == 0):
        raise ValueError(f"invalid {name} for opening {mark['id']!r}")
    return value


@dataclass(frozen=True)
class _Mark:
    id: str
    kind: str
    start: tuple
    unit: tuple
    length: float
    lane: tuple
    guard: list | None
    basis: str
    jamb_tolerance: float
    search_padding: float
    area_tolerance: float | None

    def local(self, point):
        x, y = point[0] - self.start[0], point[1] - self.start[1]
        ax, ay = self.unit
        return x * ax + y * ay, ax * y - ay * x


def _mark(row):
    kind = row["kind"].casefold()
    if kind not in {"door", "window"}:
        raise ValueError(f"unknown source opening kind {row['kind']!r}")
    box = _rectangle(row["box"]) if "box" in row else None
    if "guardPolygon" in row:
        guard = list(map(_point, row["guardPolygon"]))
    elif "guard" in row:
        guard = _rectangle(row["guard"])
    else:
        guard = None
    if guard is not None and (len(guard) < 3 or _polygon_area(guard) <= 0):
        raise ValueError(f"invalid aperture guard for opening {row['id']!r}")
    if "start" in row or "end" in row:
        a, b = _point(row["start"]), _point(row["end"])
        basis = "measured_jambs"
        default_jamb_tolerance = .50
    else:
        if box is None:
            raise ValueError(f"opening {row['id']!r} needs jambs or a source box")
        (left, top), _, (right, bottom), _ = box
        if right - left >= bottom - top:
            middle = (top + bottom) / 2
            a, b = (left, middle), (right, middle)
        else:
            middle = (left + right) / 2
            a, b = (middle, top), (middle, bottom)
        basis = "source_box_extent"
        default_jamb_tolerance = min(2.5, .05 * _distance(a, b))
    length = _distance(a, b)
    if length <= 0 or not isfinite(length):
        raise ValueError(f"opening {row['id']!r} has no measurable width")
    ux, uy = (b[0] - a[0]) / length, (b[1] - a[1]) / length
    jamb_tolerance = _limit(row, "jambTolerance", default_jamb_tolerance, positive=True)
    footprint = box or guard
    lateral = [ux * (y - a[1]) - uy * (x - a[0]) for x, y in footprint or (a,)]
    # Legacy review boxes can have integer bounds rounded by half a drawing
    # unit. Explicit jamb/guard geometry defaults to the marked lane.
    default_transverse = .50 if basis == "source_box_extent" else (
        jamb_tolerance if footprint is None else 0.)
    across_tolerance = _limit(row, "transverseTolerance", default_transverse)
    lane = min(lateral) - across_tolerance, max(lateral) + across_tolerance
    padding = min(2.5, .25 * (lane[1] - lane[0]))
    if guard is None and box is not None:
        along_guard = length * .12
        across_guard = (max(lateral) - min(lateral)) * .08
        guard = [(a[0] + ux * x - uy * y, a[1] + uy * x + ux * y)
                 for x, y in ((along_guard, min(lateral) + across_guard),
                              (length - along_guard, min(lateral) + across_guard),
                              (length - along_guard, max(lateral) - across_guard),
                              (along_guard, max(lateral) - across_guard))]
    area_tolerance = None if guard is None else _limit(
        row, "clearToleranceArea", max(1e-8, _polygon_area(guard) * 1e-6))
    return _Mark(row["id"], kind, a, (ux, uy), length, lane, guard, basis,
                 jamb_tolerance, padding, area_tolerance)


@dataclass(frozen=True)
class _Match:
    coverage: float
    jamb_errors: tuple
    lateral_excess: float
    aligned: bool
    both_jambs: bool
    geometry_basis: str
    fit: int


def _compare(mark, a, b, geometry_basis):
    (along_a, cross_a), (along_b, cross_b) = sorted((mark.local(a), mark.local(b)))
    axial_length = along_b - along_a
    if axial_length <= 0 or abs(cross_b - cross_a) > .213 * axial_length:  # 12 degrees
        return None
    excess = max(0., mark.lane[0] - min(cross_a, cross_b), max(cross_a, cross_b) - mark.lane[1])
    if excess > mark.search_padding + 1e-8:
        return None
    intersection = max(0., min(mark.length, along_b) - max(0., along_a))
    source_ratio, predicted_ratio = intersection / mark.length, intersection / axial_length
    if predicted_ratio < .55:
        return None
    errors = abs(along_a), abs(along_b - mark.length)
    aligned = excess <= 1e-8
    both = max(errors) <= mark.jamb_tolerance and aligned
    axial_fit = intersection / (max(along_b, mark.length) - min(along_a, 0.))
    mid_cross = (cross_a + cross_b) / 2
    perpendicular_error = abs(mid_cross - (mark.lane[0] + mark.lane[1]) / 2)
    lane_size = mark.lane[1] - mark.lane[0]
    fit = round(10000 * axial_fit / (1 + perpendicular_error / max(lane_size, mark.jamb_tolerance)))
    return _Match(source_ratio, errors, excess, aligned, both, geometry_basis, fit)


def _best_match(mark, geometry):
    supported = [_compare(mark, a, b, basis) for basis, a, b in geometry]
    choices = [match for match in supported if match is not None]
    return max(choices, default=None, key=lambda m: (m.both_jambs, m.coverage >= .30, m.aligned, m.fit))


def _geometry(row):
    spans = [("observation", _point(row["start"]), _point(row["end"]))]
    if threshold := row.get("placementThreshold"):
        spans.append(("placement_threshold", _point(threshold["start"]), _point(threshold["end"])))
    return spans


def _hosts(row):
    ids = set(row.get("hostWallIds") or ()) | set(row.get("placementHostWallIds") or ())
    if row.get("hostWallId"):
        ids.add(row["hostWallId"])
    return {v for v in ids if isinstance(v, str) and v}


def _optimal_assignment(weights, n_predictions):
    """Maximum-weight rectangular assignment, with one spare column per mark."""
    count = len(weights)
    column_count = n_predictions + count
    assigned = [0] * (column_count + 1)
    from_column = [0] * (column_count + 1)
    row_potential = [0] * (count + 1)
    column_potential = [0] * (column_count + 1)
    for row in range(1, count + 1):
        assigned[0] = row
        remaining = [float("inf")] * (column_count + 1)
        visited = [False] * (column_count + 1)
        column = 0
        while True:
            visited[column] = True
            runner = assigned[column]
            delta, next_column = float("inf"), 0
            for candidate in range(1, column_count + 1):
                if visited[candidate]:
                    continue
                reduced = (-weights[runner - 1].get(candidate - 1, 0)
                           - row_potential[runner] - column_potential[candidate])
                if reduced < remaining[candidate]:
                    remaining[candidate] = reduced
                    from_column[candidate] = column
                if remaining[candidate] < delta:
                    delta, next_column = remaining[candidate], candidate
            for i in range(column_count + 1):
                if visited[i]:
                    row_potential[assigned[i]] += delta
                    column_potential[i] -= delta
                else:
                    remaining[i] -= delta
            column = next_column
            if not assigned[column]:
                break
        while column:
            previous = from_column[column]
            assigned[column] = assigned[previous]
            column = previous
    return {row - 1: column - 1 for column, row in enumerate(assigned) if column and row
            and column - 1 in weights[row - 1]}


def _clearance(mark, solids, coverage):
    if mark.guard is None or solids is None:
        return None, None, []
    if not solids:
        return True, 0., []
    measured = coverage(mark.guard, solids)
    area = measured["unionArea"]
    owners = measured["contributingOwners"] if area > mark.area_tolerance else []
    return area <= mark.area_tolerance, area, owners


def clearance_polygon(mark):
    """Return the source guard also used for this opening's clearance score."""
    return _mark(mark).guard


def _item(mark, prediction, matched, duplicates, solids, coverage):
    clear, guard_area, owners = _clearance(mark, solids, coverage)
    kind_ok = prediction is not None and prediction["kind"].casefold() == mark.kind
    jambs_ok = matched is not None and matched.both_jambs
    if prediction is None:
        status = "missed"
    elif not kind_ok:
        status = "wrong_type"
    elif not jambs_ok:
        status = "partial_jambs"
    elif clear is None:
        status = "clearance_unmeasured"
    else:
        status = "correct" if clear else "blocked"
    return {
        "id": mark.id, "kind": mark.kind.capitalize(), "sourceJambBasis": mark.basis,
        "predictionId": None if prediction is None else prediction["id"],
        "geometryBasis": None if matched is None else matched.geometry_basis,
        "status": status, "typeCorrect": kind_ok, "bothJambsMatched": jambs_ok,
        "sourceSpanMatchedFraction": None if matched is None else matched.coverage,
        "entranceError": None if matched is None else matched.jamb_errors[0],
        "exitError": None if matched is None else matched.jamb_errors[1],
        "transverseJambExcess": None if matched is None else matched.lateral_excess,
        "jambTolerance": mark.jamb_tolerance, "physicallyClear": clear,
        "guardPolygon": mark.guard, "guardIntrusionArea": guard_area, "guardAreaTolerance": mark.area_tolerance,
        "guardIntrusionOwnerIds": owners, "duplicatePredictionIds": duplicates,
    }


def _summary(items):
    return {
        "marked": len(items),
        "located": sum(row["predictionId"] is not None for row in items),
        "typeCorrect": sum(row["typeCorrect"] for row in items),
        "bothJambsMatched": sum(row["bothJambsMatched"] for row in items),
        "typeAndJambsMatched": sum(row["bothJambsMatched"] and row["typeCorrect"] for row in items),
        "clear": sum(row["physicallyClear"] is True for row in items),
        "scoredClear": sum(row["physicallyClear"] is not None for row in items),
        "usable": sum(row["status"] == "correct" for row in items),
        "blocked": sum(row["physicallyClear"] is False for row in items),
        "wrongType": sum(row["status"] == "wrong_type" for row in items),
        "partialJambs": sum(row["status"] == "partial_jambs" for row in items),
        "missed": sum(row["status"] == "missed" for row in items),
        "duplicatePredictions": sum(len(row["duplicatePredictionIds"]) for row in items),
    }


def score_openings(marks, openings, solids=None, *, coverage=None):
    """Measure full opening predictions, using native page coordinates.

    Source marks take id, kind, and either a box or both endpoints. An optional
    box also bounds the lane for explicit endpoints. guardPolygon or guard
    supplies an independently registered clearance region. With only a box,
    the central 76% of its length and 84% of its depth supply the guard.
    Unmeasured clearance stays null.
    Predictions outside the marked regions are unreviewed under sample truth.
    """
    if solids is not None:
        solids = list(solids)
    if coverage is None and solids:
        from score_material import coverage
    marks = [_mark(row) for row in _unique_rows(marks, "source")]
    predictions = _unique_rows(openings, "predicted")
    geometry = [_geometry(row) for row in predictions]
    matches = [{j: m for j, spans in enumerate(geometry) if (m := _best_match(mark, spans)) is not None}
               for mark in marks]
    base = len(marks) + 1
    fit_scale = 10001 * base
    # Maximize typed full-jamb matches first, then type agreement and
    # localization. The geometric fit only breaks ties within those totals.
    weights = []
    for mark, candidates in zip(marks, matches, strict=True):
        row = {}
        for j, m in candidates.items():
            if m.coverage < .30:
                continue
            typed = mark.kind == predictions[j]["kind"].casefold()
            rank = 1 + base * typed + base * base * (typed and m.both_jambs)
            row[j] = rank * fit_scale + m.fit
        weights.append(row)
    assignment = _optimal_assignment(weights, len(predictions))
    assigned_predictions = set(assignment.values())
    duplicates = {i: [] for i in assignment}
    outside, unresolved, conflicts = [], [], {}
    for j, prediction in enumerate(predictions):
        if j in assigned_predictions:
            continue
        nearby = [i for i, match in enumerate(matches) if j in match]
        if not nearby:
            outside.append(prediction["id"])
        elif (len(nearby) == 1 and nearby[0] in assignment and matches[nearby[0]][j].aligned
              and marks[nearby[0]].kind == prediction["kind"].casefold()):
            duplicates[nearby[0]].append(prediction["id"])
        else:
            unresolved.append(prediction["id"])
            # A mark can receive its correct door plus a competing window
            # observation on the same wall. Keep the ambiguity inventory
            # intact and flag strong conflicts separately. Never count the
            # spare observation as a second successful detection.
            competing = []
            for i in nearby:
                if i not in assignment:
                    continue
                winner = assignment[i]
                if (marks[i].kind == predictions[winner]["kind"].casefold()
                        and marks[i].kind != prediction["kind"].casefold()
                        and matches[i][j].aligned and matches[i][winner].aligned
                        and min(matches[i][j].coverage, matches[i][winner].coverage) >= .75
                        and _hosts(predictions[winner]) & _hosts(prediction)):
                    competing.append(i)
            if len(competing) == 1:
                conflicts.setdefault(marks[competing[0]].id, []).append(prediction["id"])
    items = [
        _item(mark, predictions[j] if j is not None else None, matches[i].get(j),
              duplicates.get(i, []), solids, coverage)
        for i, mark in enumerate(marks) for j in (assignment.get(i),)
    ]
    summary = _summary(items)
    summary.update(outsideReviewedMarks=len(outside), ambiguousPredictions=len(unresolved))
    return {
        "summary": summary, "byKind": {k: _summary([row for row in items if row["kind"] == k])
                                       for k in ("Door", "Window")},
        "items": items,
        "duplicates": {row["id"]: row["duplicatePredictionIds"] for row in items if row["duplicatePredictionIds"]},
        "outsideReviewedMarkPredictionIds": outside,
        "ambiguousPredictionIds": unresolved,
        "conflictingKindsByMark": conflicts,
    }
