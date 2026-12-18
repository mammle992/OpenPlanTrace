"""Measure finite, placed material against independently marked source regions."""
from math import acos, ceil, cos, dist, isfinite, sin


EPS = 1e-9
ARC_SAGITTA = 0.005


def point(value):
    coords = (value["x"], value["y"]) if isinstance(value, dict) else tuple(value)
    if len(coords) != 2 or not all(isinstance(v, (int, float)) and isfinite(v) for v in coords):
        raise ValueError("expected a finite drawing point")
    return coords


def subtract(a, b):
    return a[0] - b[0], a[1] - b[1]


def cross(a, b):
    return a[0] * b[1] - a[1] * b[0]


def edges(poly):
    return zip(poly, (*poly[1:], poly[0]), strict=True)


def signed_area(poly):
    return sum(cross(subtract(a, poly[0]), subtract(b, poly[0])) for a, b in edges(poly)) / 2


def polygon(values):
    poly = tuple(map(point, values))
    if poly and poly[0] == poly[-1]:
        poly = poly[:-1]
    if len(poly) < 3 or abs(signed_area(poly)) <= EPS or len(set(poly)) != len(poly):
        raise ValueError("expected a finite nondegenerate polygon")
    if signed_area(poly) < 0:
        poly = poly[::-1]
    # The placement packet carries convex strips and junction pieces. Work
    # with the same domain for source regions so clipping is unambiguous.
    for a, b in edges(poly):
        if any(cross(subtract(b, a), subtract(p, a)) < -EPS for p in poly):
            raise ValueError("material source and placement polygons must be convex")
    return poly


def box_polygon(box):
    left, top, right, bottom = box
    if not left < right or not top < bottom:
        raise ValueError("expected nonempty [left, top, right, bottom]")
    return polygon(((left, top), (right, top), (right, bottom), (left, bottom)))


def region(mark):
    if "polygon" in mark:
        return polygon(mark["polygon"])
    return box_polygon(mark["box"])


def bounds(poly):
    x, y = zip(*poly)
    return min(x), min(y), max(x), max(y)


def intersects(a, b):
    return a[0] < b[2] and a[2] > b[0] and a[1] < b[3] and a[3] > b[1]


def clip(subject, mask):
    """Convex intersection in the original page frame."""
    for p, q in edges(mask):
        delta = subtract(q, p)
        out = []
        for a, b in edges(subject):
            u = cross(delta, subtract(a, p))
            v = cross(delta, subtract(b, p))
            if u >= 0:
                out.append(a)
            if u < 0 < v or v < 0 < u:
                t = u / (u - v)
                out.append((a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])))
        if len(out) < 3:
            return ()
        subject = tuple(out)
    return subject if signed_area(subject) > EPS else ()


def interval_union(intervals):
    total, end = 0., float("-inf")
    for lo, hi in sorted(intervals):
        if hi > end:
            total += hi - max(lo, end)
            end = hi
    return total


def segment_crossing_x(a, b, c, d):
    u, v = subtract(b, a), subtract(d, c)
    den = cross(u, v)
    if abs(den) <= EPS:
        return None
    s = subtract(c, a)
    t, k = cross(s, v) / den, cross(s, u) / den
    return a[0] + t * u[0] if 0 < t < 1 and 0 < k < 1 else None


def _union_in_group(polys):
    if len(polys) == 1:
        return signed_area(polys[0])
    stations = {p[0] for poly in polys for p in poly}
    lines = [tuple(edges(poly)) for poly in polys]
    boxes = [bounds(poly) for poly in polys]
    for i, left in enumerate(lines):
        for j, right in enumerate(lines[i + 1:], i + 1):
            if intersects(boxes[i], boxes[j]):
                for a, b in left:
                    for c, d in right:
                        x = segment_crossing_x(a, b, c, d)
                        if x is not None:
                            stations.add(x)
    ordered = sorted(stations)
    area = 0.
    for lo, hi in zip(ordered, ordered[1:]):
        if hi - lo <= EPS:
            continue
        x = (hi + lo) / 2
        intervals = []
        for (left, _, right, _), poly_lines in zip(boxes, lines, strict=True):
            if not left < x < right:
                continue
            ys = [a[1] + (x - a[0]) * (b[1] - a[1]) / (b[0] - a[0])
                  for a, b in poly_lines if min(a[0], b[0]) < x < max(a[0], b[0])]
            if ys:
                intervals.append((min(ys), max(ys)))
        # Between every vertex and edge-order change, union height is
        # linear. Midpoint integration is exact for these finite segments.
        area += interval_union(intervals) * (hi - lo)
    return area


def union_area(polys):
    """Exact piecewise-linear union area, grouping only overlapping bounds."""
    if not polys:
        return 0.
    boxes = [bounds(p) for p in polys]
    parents = list(range(len(polys)))

    def root(i):
        while parents[i] != i:
            parents[i] = parents[parents[i]]
            i = parents[i]
        return i

    order = sorted(range(len(polys)), key=lambda i: boxes[i][0])
    active = []
    for i in order:
        active = [j for j in active if boxes[j][2] > boxes[i][0]]
        for j in active:
            if intersects(boxes[i], boxes[j]):
                parents[root(i)] = root(j)
        active.append(i)
    groups = {}
    for i, poly in enumerate(polys):
        groups.setdefault(root(i), []).append(poly)
    return sum(_union_in_group(g) for g in groups.values())


def clipped_parts(mask, solids):
    box = bounds(mask)
    return [(owner, part) for owner, poly in solids
            if intersects(bounds(poly), box) and (part := clip(poly, mask))]


def coverage(mask, solids):
    mask = polygon(mask)
    pieces = clipped_parts(mask, solids)
    polys = [p for _, p in pieces]
    material = union_area(polys)
    return {
        "regionArea": signed_area(mask),
        "unionArea": material,
        "excessStackedArea": max(0., sum(map(signed_area, polys)) - material),
        "contributingOwners": sorted({owner for owner, _ in pieces}),
    }


def bar(a, b, thickness):
    length = dist(a, b)
    if length <= EPS or thickness <= 0 or not isfinite(thickness):
        raise ValueError("invalid finite wall span")
    dx, dy = subtract(b, a)
    nx, ny = -dy * thickness / (2 * length), dx * thickness / (2 * length)
    return polygon(((a[0]-nx, a[1]-ny), (b[0]-nx, b[1]-ny),
                    (b[0]+nx, b[1]+ny), (a[0]+nx, a[1]+ny)))


def span_polygons(span, thickness):
    arc = span.get("curve")
    if arc is None:
        yield bar(point(span["start"]), point(span["end"]), thickness)
        return
    center = point(arc["center"])
    radius = arc["radius"]
    low, high = radius - thickness / 2, radius + thickness / 2
    start, sweep = arc["startAngle"], arc["sweep"]
    if not low > 0 or not 0 < abs(sweep) <= 2 * 3.141592653589793 + EPS:
        raise ValueError("unsupported curved wall annulus")
    stride = min(0.2, 2 * acos(max(-1., 1. - ARC_SAGITTA / high)))
    count = max(1, ceil(abs(sweep) / max(stride, EPS)))
    if count > 4096:
        raise ValueError("curved wall tessellation exceeds QA limit")

    def at(r, theta):
        return center[0] + r * cos(theta), center[1] + r * sin(theta)

    for i in range(count):
        a, b = (start + sweep * j / count for j in (i, i + 1))
        yield polygon((at(low, a), at(high, a), at(high, b), at(low, b)))


def placed_material(placement):
    """Read physical barriers, layers and junction patches only."""
    solids, strips = [], []
    ready = [w for w in placement["barriers"] if not w.get("requiresReview", False)]
    owners = {w["wallId"] for w in ready}
    for wall in ready:
        owner = wall["wallId"]
        if not wall["thicknessKnown"]:
            raise ValueError(f"ready barrier {owner} has unknown physical thickness")
        for span in wall["spans"]:
            pieces = list(span_polygons(span, wall["thickness"]))
            solids.extend((owner, p) for p in pieces)
            if not span.get("curve"):
                a, b = map(point, (span["start"], span["end"]))
                dx, dy = subtract(b, a)
                length = dist(a, b)
                strips.append((owner, pieces[0], (dx / length, dy / length)))
        for key in ("materialLayers", "junctionMaterial"):
            solids.extend((owner, polygon(piece["outline"])) for piece in wall.get(key, ()))
    # Same eligibility as MaterialPage::append. Corner polygons belong to
    # several ready walls but must contribute exactly once, never as a strip.
    for corner in placement.get("cornerJunctions", ()):
        if (not corner["requiresReview"] and corner.get("materialAdded") is not False
                and corner["wallIds"] and owners.issuperset(corner["wallIds"])):
            solids.append((corner["id"], polygon(corner["polygon"])))
    return solids, strips


def duplicate_regions(strips):
    """Overlapping, nearly parallel bodies, excluding perpendicular contacts."""
    result = []
    sorted_strips = sorted(((bounds(poly), owner, poly, axis) for owner, poly, axis in strips),
                           key=lambda row: row[0][0])
    for i, (box, owner, poly, axis) in enumerate(sorted_strips):
        for other_box, other, other_poly, other_axis in sorted_strips[i + 1:]:
            if other_box[0] >= box[2]:
                break
            if (owner != other and abs(cross(axis, other_axis)) <= 0.07
                    and intersects(box, other_box) and (overlap := clip(poly, other_poly))):
                result.append((" / ".join(sorted((owner, other))), overlap))
    return result


def axis_length(mark, mask):
    axis = mark.get("axis")
    if isinstance(axis, (list, tuple)):
        length = dist(*map(point, axis))
    elif axis in (0, 1) or "box" in mark:
        left, top, right, bottom = bounds(mask)
        length = (right-left, bottom-top)[axis] if axis in (0, 1) else max(right-left, bottom-top)
    else:
        # For a polygon without an independent axis, take the direction
        # of its longest face. The scope is still the marked material.
        a, b = max(edges(mask), key=lambda edge: dist(*edge))
        length = dist(a, b)
    if length <= EPS:
        raise ValueError(f"wall mark {mark['id']} has no measured length")
    return length


def score_walls(marks, solids):
    result = {}
    for mark in marks:
        poly = region(mark)
        measured = coverage(poly, solids)
        length = axis_length(mark, poly)
        fraction = min(1., measured["unionArea"] / measured["regionArea"])
        result[mark["id"]] = {
            "role": mark.get("role", "unclassified"),
            "building": mark.get("building"),
            "sourceLength": length,
            "equivalentReadyLength": fraction * length,
            "coverageFraction": fraction,
            **measured,
        }
    return result


def compare_regions(marks, previous, candidate, area_epsilon, *, loss=False):
    """Find spatially new incursions or lost material even at equal total area."""
    result = {}
    for mark in marks:
        mask = region(mark)
        old = [p for _, p in clipped_parts(mask, previous)]
        new = [p for _, p in clipped_parts(mask, candidate)]
        reference = old if loss else new
        if not reference:
            continue
        area = union_area(old + new) - union_area(new if loss else old)
        if area > mark.get("comparisonAreaTolerance", area_epsilon):
            result[mark["id"]] = area
    return result
