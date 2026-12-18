"""Measure connection geometry against independently registered source marks."""

from collections import defaultdict
from math import dist, hypot, isfinite, sqrt
from score_openings import clearance_polygon


EPS = 1e-8
ALIGNMENT = 0.97


def _point(value):
    x, y = (value["x"], value["y"]) if isinstance(value, dict) else value
    x, y = float(x), float(y)
    if not isfinite(x) or not isfinite(y):
        raise ValueError("nonfinite connection coordinate")
    return (x, y)


def _minus(a, b):
    return a[0] - b[0], a[1] - b[1]


def _dot(a, b):
    return a[0] * b[0] + a[1] * b[1]


def _cross(a, b):
    return a[0] * b[1] - a[1] * b[0]


def _unit(a, b):
    dx, dy = _minus(b, a)
    length = hypot(dx, dy)
    if length <= EPS:
        raise ValueError("source connection mark has no length")
    return dx / length, dy / length


def _finite_tolerance(value):
    value = float(value)
    if not isfinite(value) or value <= EPS:
        raise ValueError("a connection mark needs a finite, positive tolerance")
    return value


def _box_polygon(box):
    l, t, r, b = map(float, box)
    if not all(map(isfinite, (l, t, r, b))) or l >= r or t >= b:
        raise ValueError("invalid connection mark box")
    return [(l, t), (r, t), (r, b), (l, b)]


def _segments(polygon):
    return list(zip(polygon, polygon[1:] + polygon[:1]))


def _signed_area(polygon):
    if not polygon:
        return 0.
    origin = polygon[0]
    return sum(_cross(_minus(a, origin), _minus(b, origin))
               for a, b in _segments(polygon)) * 0.5


def _bounds(points):
    x, y = zip(*points)
    return min(x), min(y), max(x), max(y)


def _clip_linear(interval, origin, delta, low, high):
    """Intersect an interval with a linear range along the parameter."""
    if abs(delta) <= EPS:
        return interval if low - EPS <= origin <= high + EPS else None
    a, b = sorted(((low - origin) / delta, (high - origin) / delta))
    start, end = max(a, interval[0]), min(b, interval[1])
    return (start, end) if start <= end + EPS else None


def _polygon_clip(a, b, polygon, *, strict=False):
    """Return the fraction of [a,b] inside a convex audited guard."""
    direction = _minus(b, a)
    sign = 1. if _signed_area(polygon) > 0 else -1.
    interval = (0., 1.)
    for p, q in _segments(polygon):
        edge = _minus(q, p)
        if hypot(*edge) <= EPS:
            continue
        inward = sign * _cross(edge, _minus(a, p))
        travel = sign * _cross(edge, direction)
        if strict and abs(travel) <= EPS and inward <= EPS:
            return None
        interval = _clip_linear(interval, inward, travel, EPS if strict else 0., float("inf"))
        if interval is None:
            return None
    return interval


def _union(intervals):
    result = []
    for start, end in sorted(intervals):
        if end <= start + EPS:
            continue
        if result and start <= result[-1][1] + EPS:
            result[-1] = result[-1][0], max(result[-1][1], end)
        else:
            result.append((start, end))
    return result


def _capsule_intervals(a, b, p, q, radius):
    """Set of parameters on [a,b] within radius of finite segment [p,q]."""
    axis = _unit(p, q)
    d, length = _minus(b, a), dist(p, q)
    base = _minus(a, p)
    along = _clip_linear((0., 1.), _dot(base, axis), _dot(d, axis), 0., length)
    if along is not None:
        strip = _clip_linear(along, _cross(axis, base), _cross(axis, d), -radius, radius)
        if strip is not None:
            yield strip
    norm = _dot(d, d)
    if norm <= EPS ** 2:
        return
    for center in (p, q):
        offset = _minus(a, center)
        at = -_dot(offset, d) / norm
        closest = (offset[0] + d[0] * at, offset[1] + d[1] * at)
        depth = radius ** 2 - _dot(closest, closest)
        if depth > 0.:
            reach = sqrt(depth / norm)
            lo, hi = max(0., at - reach), min(1., at + reach)
            if hi > lo:
                yield lo, hi


def _corridor(a, b, route):
    return _union(interval for p, q, tolerance in route
                  for interval in _capsule_intervals(a, b, p, q, tolerance))


def _in_corridor(a, b, route):
    intervals = _corridor(a, b, route)
    return len(intervals) == 1 and intervals[0][0] <= EPS and intervals[0][1] >= 1. - EPS


def _simple(polygon):
    segments = _segments(polygon)
    if len(polygon) < 3 or len(set(polygon)) != len(polygon) or abs(_signed_area(polygon)) <= EPS:
        return False

    def on_segment(p, a, b):
        return abs(_cross(_minus(b, a), _minus(p, a))) <= EPS and all(
            min(u, v) - EPS <= w <= max(u, v) + EPS for u, v, w in zip(a, b, p)
        )

    for i, (a, b) in enumerate(segments):
        if dist(a, b) <= EPS:
            return False
        c = segments[(i + 1) % len(segments)][1]
        if on_segment(c, a, b) or on_segment(a, b, c):
            return False
        for j in range(i + 2, len(segments)):
            if i == 0 and j == len(segments) - 1:
                continue
            c, d = segments[j]
            if any(max(a[k], b[k]) + EPS < min(c[k], d[k])
                   or max(c[k], d[k]) + EPS < min(a[k], b[k]) for k in (0, 1)):
                continue
            u, v = (_cross(_minus(b, a), _minus(p, a)) for p in (c, d))
            s, t = (_cross(_minus(d, c), _minus(p, c)) for p in (a, b))
            if u * v < 0. and s * t < 0.:
                return False
            if any(on_segment(p, x, y) for p, x, y in ((c,a,b), (d,a,b), (a,c,d), (b,c,d))):
                return False
    return True


def _stable_rows(rows, label):
    rows = list(rows)
    result = {row["id"]: row for row in rows}
    if len(result) != len(rows) or any(not isinstance(key, str) or not key for key in result):
        raise ValueError(f"duplicate or invalid {label} id")
    return result


def _threshold(edge):
    return edge["kind"] in ("DoorThreshold", "WindowThreshold")


def _material(edge):
    return edge.get("addsWallMaterial") is not False or edge.get("contributesWallMaterial") is not False


def _guard(mark):
    points = clearance_polygon(mark)
    if points is None:
        return None
    points = [_point(point) for point in points]
    if not _simple(points):
        raise ValueError("invalid opening guard polygon")
    direction = 1. if _signed_area(points) > 0. else -1.
    if any(direction * _cross(_minus(b, a), _minus(c, b)) < -EPS
           for (a, b), (_, c) in zip(_segments(points), _segments(points[1:] + points[:1]))):
        raise ValueError("opening guard polygon must be convex")
    return points


def _opening(mark, guard):
    if mark["kind"] not in ("Door", "Window"):
        raise ValueError("invalid source opening kind")
    start, end = _point(mark["start"]), _point(mark["end"])
    axis, length = _unit(start, end), dist(start, end)
    tolerance = _finite_tolerance(mark.get("jambTolerance", mark.get("tolerance", .5)))
    footprint = _box_polygon(mark["box"]) if "box" in mark else guard
    lateral = [_cross(axis, _minus(point, start)) for point in footprint] if footprint else [0.]
    # The guarded middle can be narrower than the measured rough opening
    # frame. A source box, when supplied, governs the lane.
    across = float(mark.get("transverseTolerance", tolerance if "box" not in mark else 0.))
    if not isfinite(across) or across < 0.:
        raise ValueError("invalid opening transverse tolerance")
    return start, axis, length, tolerance, min(lateral)-across, max(lateral)+across, guard


def _opening_candidate(mark, a, b):
    start, axis, length, tolerance, low, high, guard = mark
    points = [_minus(point, start) for point in (a, b)]
    along = sorted(_dot(point, axis) for point in points)
    lateral = [_cross(axis, point) for point in points]
    errors = (abs(along[0]), abs(along[1] - length))
    if not all(low <= y <= high for y in lateral):
        return None
    overlap = max(0., min(along[1], length) - max(0., along[0])) / length
    touches = guard is not None and _polygon_clip(a, b, guard, strict=True)
    if overlap < .5 and not touches:
        return None
    alignment = abs(_dot(_unit(a, b), axis))
    return errors, alignment >= ALIGNMENT and max(errors) <= tolerance


def _corresponds(observation, a, b, mark):
    """Bind a native leaf or inner frame to this rough aperture.

    Native geometry may be reversed, inset and offset to the other wall
    face. This is an identity check, separate from the measured jamb test.
    """
    if "start" not in observation or "end" not in observation:
        return False
    p, q = _point(observation["start"]), _point(observation["end"])
    axis = _unit(a, b)
    if dist(p, q) <= EPS or abs(_dot(axis, _unit(p, q))) < ALIGNMENT:
        return False
    _, _, _, tolerance, low, high, _ = mark
    # A narrow guard describes clearance, not the full host wall. Allow
    # a face offset of one audited lane width, while rejecting remote cuts.
    if max(abs(_cross(axis, _minus(x, a))) for x in (p, q)) > max(high-low, tolerance) + EPS:
        return False
    lo, hi = sorted(_dot(axis, _minus(x, a)) for x in (p, q))
    overlap = min(hi, dist(a, b)) - max(lo, 0.)
    return overlap + EPS >= .5 * max(hi-lo, dist(a, b))


def _thresholds(marks, edges, points, false_connection, observed):
    guards = {key: _guard(mark) for key, mark in marks.items()}
    decoded = {key: _opening(mark, guards[key]) for key, mark in marks.items() if "start" in mark}
    matches, issues = defaultdict(list), defaultdict(list)
    blocked_edge_ids = set()
    unscored = []
    for eid, edge in edges.items():
        a, b = points[eid]
        if dist(a, b) <= EPS:
            continue
        if not _threshold(edge):
            for key, guard in guards.items():
                clip = _polygon_clip(a, b, guard, strict=True) if guard is not None else None
                if clip is not None and (clip[1] - clip[0]) * dist(a, b) > EPS:
                    issues[key].append(eid)
                    blocked_edge_ids.add(eid)
                    false_connection("opening", key, "non_threshold_crossing", [eid])
            continue

        candidates = sorted((geometry[0], key, geometry[1])
                            for key, mark in decoded.items()
                            if (geometry := _opening_candidate(mark, a, b)) is not None)
        if not candidates:
            # An unaudited rough jamb has no match target. The independently
            # marked cut can still prove an explicit material crossing false.
            intersected = [key for key, guard in guards.items() if guard is not None
                           and (hit := _polygon_clip(a, b, guard, strict=True)) is not None
                           and (hit[1] - hit[0]) * dist(a, b) > EPS]
            if _material(edge) and intersected:
                for key in intersected:
                    issues[key].append(eid)
                    blocked_edge_ids.add(eid)
                    false_connection("opening", key, "threshold_adds_or_contributes_material", [eid])
            else:
                unscored.append(eid)
            continue
        valid = [(errors, key) for errors, key, within in candidates if within
                 and edge["kind"] == marks[key]["kind"] + "Threshold"]
        best = min(valid, default=None, key=lambda item: sum(item[0]))
        errors, key = best if best is not None else candidates[0][:2]
        reason = None
        if _material(edge):
            reason = "threshold_adds_or_contributes_material"
        elif len(edge.get("openingIds", ())) != 1:
            reason = "threshold_missing_unique_opening"
        elif observed is not None and edge["openingIds"][0] not in observed:
            reason = "threshold_missing_native_opening"
        elif best is None:
            reason = "wrong_threshold_type" if edge["kind"] != marks[key]["kind"] + "Threshold" else "threshold_misses_jamb"
        elif len(valid) > 1:
            reason = "ambiguous_threshold"
        elif observed is not None:
            native = observed[edge["openingIds"][0]]
            if native.get("kind") != marks[key]["kind"]:
                reason = "threshold_native_type_mismatch"
            elif not _corresponds(native, a, b, decoded[key]):
                reason = "threshold_native_geometry_mismatch"
        if reason:
            issues[key].append(eid)
            blocked_edge_ids.add(eid)
            false_connection("opening", key, reason, [eid])
        else:
            matches[key].append((sum(errors), eid, errors))

    result, matched_edges = {}, {}
    for key in marks:
        found = sorted(matches[key])
        if found:
            _, best_edge, errors = found[0]
            matched_edges[best_edge] = key
            for _, duplicate, _ in found[1:]:
                blocked_edge_ids.add(duplicate)
                issues[key].append(duplicate)
                false_connection("opening", key, "duplicate_threshold", [duplicate])
            result[key] = dict(status="matched", edgeId=best_edge, jambErrors=list(errors),
                               falseEdgeIds=sorted(set(issues[key])))
        else:
            status = "unlinked" if key in decoded else "unscored"
            result[key] = dict(status="false" if issues[key] else status,
                               falseEdgeIds=sorted(set(issues[key])))
    return result, matched_edges, blocked_edge_ids, sorted(unscored)


def _join(mark, edges, points, invalid, false_connection):
    arms = mark.get("arms", ())
    expected = mark.get("expected", "connected")
    if expected not in ("connected", "disconnected"):
        raise ValueError("invalid expected join")
    if not arms:
        clip = _box_polygon(mark["box"])
        contacts = [eid for eid, edge in edges.items()
                    if eid not in invalid and not _threshold(edge) and edge["kind"] != "Wall"
                    and _polygon_clip(*points[eid], clip) is not None]
        return dict(status="probe_only", contacts=sorted(contacts), expected=expected)
    if len(arms) < 2:
        raise ValueError("a connection join requires at least two surveyed arms")
    route = [(_point(arm["start"]), _point(arm["end"]),
              _finite_tolerance(arm.get("tolerance", mark.get("tolerance")))) for arm in arms]
    axes = [_unit(a, b) for a, b, _ in route]
    if mark.get("box") is not None:
        clip = _box_polygon(mark["box"])
    else:
        pad = max(radius for _, _, radius in route)
        l, t, r, b = _bounds([p for start, end, _ in route for p in (start, end)])
        clip = _box_polygon((l-pad, t-pad, r+pad, b+pad))
    nodes_at = defaultdict(set)
    witnesses = [set() for _ in route]
    for eid, edge in edges.items():
        if eid in invalid or _threshold(edge):
            continue
        a, b = points[eid]
        length = dist(a, b)
        span = _polygon_clip(a, b, clip)
        if span is None or span[1] <= span[0] + EPS or length <= EPS:
            continue
        route_intervals = _corridor(a, b, route) if expected == "connected" else [(0., 1.)]
        for interval_id, (lo, hi) in enumerate(route_intervals):
            lo, hi = max(lo, span[0]), min(hi, span[1])
            if hi <= lo + EPS:
                continue
            # Disjoint clips share no graph incidence. A route cannot leave
            # the surveyed corridor and re-enter through another joint.
            chunk = eid, interval_id
            if lo <= EPS:
                nodes_at[edge["startNodeId"]].add(chunk)
            if hi >= 1. - EPS:
                nodes_at[edge["endNodeId"]].add(chunk)
            if edge["kind"] != "Wall":
                continue
            axis = _unit(a, b)
            for i, (_, point, radius) in enumerate(route):
                offset = _minus(point, a)
                station = _dot(offset, axis)
                if abs(_cross(axis, offset)) <= radius and lo*length-EPS <= station <= hi*length+EPS \
                        and abs(_dot(axes[i], axis)) >= ALIGNMENT:
                    witnesses[i].add(chunk)

    neighbors = defaultdict(set)
    for group in nodes_at.values():
        for eid in group:
            neighbors[eid].update(group - {eid})
    supported = sum(bool(witness) for witness in witnesses)
    connection = set()
    if supported == len(route):
        for first in sorted(witnesses[0]):
            visited, queue = set(), [first]
            while queue:
                edge = queue.pop()
                if edge not in visited:
                    visited.add(edge)
                    queue.extend(neighbors[edge] - visited)
            if all(visited.intersection(group) for group in witnesses):
                connection = visited
                break
    status = "connected" if connection else "open" if supported == len(route) else "unobserved"
    connection_ids = sorted({eid for eid, _ in connection})
    if expected == "disconnected" and connection:
        status = "false"
        false_connection("join", mark["id"], "forbidden_local_bridge", connection_ids)
    elif expected == "disconnected" and supported == len(route):
        status = "correctly_disconnected"
    return dict(status=status, expected=expected, supportedArms=supported,
                surveyedArms=len(route), edgeIds=connection_ids)


def _coverage(segments, edge_pairs, tolerance, gaps=None):
    """Measure unique source arclength. Repeated or overlapping edges earn no extra length."""
    expected, placed = 0., 0.
    for a, b in segments:
        length = dist(a, b)
        if length <= EPS:
            continue
        expected += length
        axis = _unit(a, b)
        spans = []
        for p, q in edge_pairs:
            if dist(p, q) > EPS and abs(_dot(axis, _unit(p, q))) >= ALIGNMENT:
                normal = _cross(axis, _minus(p, a))
                movement = _cross(axis, _minus(q, p))
                inside = _clip_linear((0., 1.), normal, movement, -tolerance, tolerance)
                if inside is not None:
                    position = _dot(_minus(p, a), axis)
                    delta = _dot(_minus(q, p), axis)
                    lo, hi = sorted((position + delta * inside[0], position + delta * inside[1]))
                    spans.append((max(0., lo), min(length, hi)))
        covered = _union(spans)
        placed += sum(hi-lo for lo, hi in covered)
        if gaps is not None:
            at = lambda x: [a[0] + axis[0]*x, a[1] + axis[1]*x]
            previous = 0.
            for lo, hi in (*covered, (length, length)):
                # Suppress insignificant registration roundoff in the list.
                # The continuous coverage score retains this missing length.
                if lo - previous > max(1e-4, tolerance*0.001):
                    gaps.append(dict(start=at(previous), end=at(lo), length=round(lo-previous, 8)))
                previous = hi
    return placed / expected if expected > EPS else 0.


def _ring(ring, nodes, edges):
    ids = ring["edgeIds"]
    joint = defaultdict(set)
    pairs = set()
    for eid in ids:
        if eid not in edges:
            return None
        edge = edges[eid]
        a, b = edge["startNodeId"], edge["endNodeId"]
        pair = tuple(sorted((a, b)))
        if a == b or pair in pairs:
            return None
        pairs.add(pair)
        joint[a].add(b)
        joint[b].add(a)
    if len(joint) < 3 or any(len(adjacent) != 2 for adjacent in joint.values()):
        return None
    node_order = ring["nodeIds"]
    if len(node_order) != len(joint) or set(node_order) != set(joint):
        return None
    if {tuple(sorted(pair)) for pair in _segments(node_order)} != pairs:
        return None
    polygon = [nodes[nodeid] for nodeid in node_order]
    published = [_point(p) for p in ring["polygon"]]
    if len(published) != len(polygon) or any(dist(a, b) > EPS for a, b in zip(polygon, published)):
        return None
    declared_area = float(ring["areaDrawingUnitsSquared"])
    area = abs(_signed_area(polygon))
    if not isfinite(declared_area) or abs(area - declared_area) > max(1e-4, area*1e-7):
        return None
    return polygon if _simple(polygon) else None


def _perimeter(mark, rings, nodes, edges, points, matched, bad, thresholds, false_connection):
    source = [_point(p) for p in mark["polygon"]]
    if len(source) > 3 and source[0] == source[-1]:
        source.pop()
    if not _simple(source):
        raise ValueError("source perimeter must be a simple, nondegenerate polygon")
    tolerance = _finite_tolerance(mark["tolerance"])
    area_limit = float(mark.get("areaTolerance", .07))
    if not isfinite(area_limit) or not 0. < area_limit < 1.:
        raise ValueError("perimeter area tolerance must be between 0 and 1")
    required_list = mark.get("requiredOpeningIds", mark.get("openingIds", ()))
    required = set(required_list)
    if len(required_list) != len(required) or not required.issubset(thresholds):
        raise ValueError(f"perimeter {mark['id']} references missing or repeated opening marks")
    source_segments = _segments(source)
    source_route = [(a, b, tolerance) for a, b in source_segments]
    area = abs(_signed_area(source))
    visible = [pair for eid, pair in points.items() if eid not in bad
               and (not _threshold(edges[eid]) or eid in matched)]
    missing_spans = []
    coverage = _coverage(source_segments, visible, tolerance, missing_spans)
    source_box = _bounds(source)
    accepted, rejected, unscored, unrelated = [], [], [], []
    linked = {key for key in required if thresholds[key]["status"] == "matched"}
    for ringid, ring in rings.items():
        keys = ring["edgeIds"]
        segments = [points[eid] for eid in keys if eid in points]
        near = _coverage(source_segments, segments, tolerance)
        if not segments:
            unrelated.append(ringid)
            continue
        bbox = _bounds([point for a, b in segments for point in (a, b)])
        # A room loop against one exterior wall is not an advertised building
        # perimeter. Consider only plausible whole-building candidates.
        span_x = min(bbox[2], source_box[2]) - max(bbox[0], source_box[0])
        span_y = min(bbox[3], source_box[3]) - max(bbox[1], source_box[1])
        broad = span_x >= .8 * (source_box[2] - source_box[0]) and span_y >= .8 * (source_box[3] - source_box[1])
        close = all(abs(a-b) <= 3*tolerance for a, b in zip(bbox, source_box))
        if not broad or not (close and near >= .35 or mark.get("exhaustive", False)
                             and ring.get("exteriorStatus") == "source_authored_exterior_wall_axis_cycle"):
            unrelated.append(ringid)
            continue
        path = _ring(ring, nodes, edges)
        seen = [matched[eid] for eid in keys if eid in matched]
        unknown = [eid for eid in keys if eid in edges and _threshold(edges[eid]) and eid not in matched]
        reason = None
        if path is None:
            reason = "invalid_ring_topology"
        elif set(keys).intersection(bad):
            reason = "ring_has_false_bridge"
        elif abs(abs(_signed_area(path)) / area - 1.) > area_limit or near < .95 \
                or any(not _in_corridor(a, b, source_route) for a, b in _segments(path)):
            reason = "ring_leaves_source_perimeter"
        elif not required.issubset(seen):
            reason = "ring_bypasses_required_openings"
        elif unknown or len(seen) != len(set(seen)):
            # Sparse marks may omit other openings. They cannot certify a ring
            # or disprove the unmatched threshold without exhaustive scope.
            if not mark.get("exhaustive", False):
                unscored.append(ringid)
                continue
            reason = "ring_has_unsupported_threshold"
        if reason:
            rejected.append(dict(ringId=ringid, reason=reason))
            false_connection("perimeter", mark["id"], reason, keys, ringid)
        else:
            accepted.append(ringid)
    status = "closed" if accepted else "unsupported" if rejected else "unscored" if unscored and coverage >= .95 else "open"
    return dict(status=status, coverageFraction=round(coverage, 8), ringIds=accepted,
                rejectedRings=rejected, unscoredRingIds=unscored,
                unrelatedRingIds=unrelated,
                uncoveredSourceSpans=missing_spans,
                requiredOpeningIds=sorted(required), unlinkedOpeningIds=sorted(required - linked))


def score_connectivity(graph, *, joins=(), perimeters=(), openings=(), opening_observations=None):
    """Score native graph geometry and keep unaudited edges and rings explicit."""
    joins = _stable_rows(joins, "join mark")
    openings = _stable_rows(openings, "opening mark")
    perimeters = _stable_rows(perimeters, "perimeter mark")
    if graph is None:
        return dict(available=False, joins={key: dict(status="unscored") for key in joins},
                    thresholds={key: dict(status="unscored") for key in openings},
                    perimeters={key: dict(status="unscored", coverageFraction=None) for key in perimeters},
                    falseConnections=[], unscoredThresholdEdgeIds=[], graphReviewGaps=None,
                    summary=dict(verifiedJoins=0, assessedJoins=0, matchedThresholds=0, assessedThresholds=0,
                                 closedPerimeters=0, assessedPerimeters=0, falseConnections=0))

    nodes = {key: _point(node["position"]) for key, node in _stable_rows(graph["nodes"], "graph node").items()}
    edges = _stable_rows(graph["edges"], "graph edge")
    rings = _stable_rows(graph["boundaryCandidates"], "graph ring")
    points = {eid: (nodes[edge["startNodeId"]], nodes[edge["endNodeId"]]) for eid, edge in edges.items()}
    false = []

    def note(mark_type, mark_id, reason, edge_ids, ring_id=None):
        row = dict(markType=mark_type, markId=mark_id, reason=reason, edgeIds=sorted(edge_ids))
        if ring_id is not None:
            row["ringId"] = ring_id
        false.append(row)

    observed = (None if opening_observations is None
                else _stable_rows(opening_observations, "native opening"))
    thresholds, matched, bad, unscored = _thresholds(openings, edges, points, note, observed)
    observed_joins = {key: _join(mark, edges, points, bad, note) for key, mark in joins.items()}
    observed_perimeters = {key: _perimeter(mark, rings, nodes, edges, points, matched, bad, thresholds, note)
                           for key, mark in perimeters.items()}
    return dict(
        available=True, joins=observed_joins, thresholds=thresholds, perimeters=observed_perimeters,
        falseConnections=false, unscoredThresholdEdgeIds=unscored,
        graphReviewGaps=sum(not row.get("connected", False) for row in graph.get("uncertainGaps", ())),
        summary=dict(
            verifiedJoins=sum(row["status"] in ("connected", "correctly_disconnected") for row in observed_joins.values()),
            assessedJoins=sum(row["status"] != "probe_only" for row in observed_joins.values()),
            matchedThresholds=len(matched),
            assessedThresholds=sum("start" in mark and "end" in mark for mark in openings.values()),
            closedPerimeters=sum(row["status"] == "closed" for row in observed_perimeters.values()),
            assessedPerimeters=sum(row["status"] != "unscored" for row in observed_perimeters.values()),
            falseConnections=len(false),
        ),
    )
