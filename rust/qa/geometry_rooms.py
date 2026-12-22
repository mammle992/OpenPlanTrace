"""Independent polygon overlap and axis-boundary diagnostics for truth v2."""
from itertools import combinations
from math import dist

from score_connectivity import _in_corridor, _simple
from score_material import (EPS, bounds, edges, intersects, interval_union, point,
                            segment_crossing_x, signed_area)


def _ring(values, transform):
    poly = tuple(map(transform, values))
    if poly and poly[0] == poly[-1]:
        poly = poly[:-1]
    if not _simple(poly):
        raise ValueError('expected simple polygon boundary')
    return poly


def _vertical(poly, x):
    ys = sorted(a[1] + (x - a[0]) * (b[1]-a[1]) / (b[0]-a[0])
                for a, b in edges(poly) if min(a[0], b[0]) < x < max(a[0], b[0]))
    return list(zip(ys[::2], ys[1::2], strict=True))


def _intersection(a, b):
    """Integrate the intersection of two simple rings between all edge crossings."""
    if not intersects(bounds(a), bounds(b)):
        return 0.
    stations = {x for x, y in a+b}
    for ab in edges(a):
        for cd in edges(b):
            x = segment_crossing_x(*ab, *cd)
            if x is not None:
                stations.add(x)
    ordered = sorted(stations)
    area = 0.
    for lo, hi in zip(ordered, ordered[1:]):
        if hi - lo <= EPS:
            continue
        x = (lo+hi)*.5
        left, right = _vertical(a, x), _vertical(b, x)
        area += (hi-lo) * interval_union((max(p, r), min(q, s)) for p, q in left
                                        for r, s in right if min(q, s) > max(p, r))
    return area


def _area(poly):
    return abs(signed_area(poly))


def _shape(row, transform, default_basis):
    shell = _ring(row['polygon'], transform)
    holes = tuple(_ring(values, transform) for values in row.get('holes', ()))
    area = _area(shell) - sum(map(_area, holes))
    if (area <= EPS or any(abs(_intersection(h, shell)-_area(h)) > 1e-6 for h in holes)
            or any(_intersection(h, k) > EPS for h, k in combinations(holes, 2))):
        raise ValueError('invalid holes')
    return row['id'], (shell, *holes), area, row.get('basis', default_basis)


def _overlap(a, b):
    return max(0., sum(_intersection(p, q) * (1 if bool(i) == bool(j) else -1)
                        for i, p in enumerate(a) for j, q in enumerate(b)))


def _boundary(a, b, tolerance):
    """Bidirectional Hausdorff criterion over whole segments, not just vertices."""
    first = [e for ring in a for e in edges(ring)]
    second = [e for ring in b for e in edges(ring)]

    def within(r):
        for source, target in ((first, second), (second, first)):
            route = [(p, q, r) for p, q in target]
            if not all(_in_corridor(p, q, route) for p, q in source):
                return False
        return True

    if within(0.):
        return 0., True
    low, high = 0., max(dist(p, q) for p in a[0] for q in b[0])
    for _ in range(28):
        mid = (low + high) * .5
        if within(mid):
            high = mid
        else:
            low = mid
    return high, within(tolerance)


def evaluate(refs, predictions, transform, limits, assign):
    expected = [_shape(r, transform, 'axis') for r in refs]
    observed = [_shape(r, point, 'axis') for r in predictions]
    candidates = []
    details = {}
    splits, merges = [], [0] * len(predictions)
    for i, (rid, parts, area, basis) in enumerate(expected):
        fits, hits = {}, []
        for j, (pid, other, measured, observed_basis) in enumerate(observed):
            if basis != observed_basis:
                continue
            overlap = _overlap(parts, other)
            if overlap <= EPS:
                continue
            if overlap >= .5*min(area, measured) and overlap >= .05*max(area, measured):
                hits.append(pid)
                merges[j] += 1
            iou = min(1., overlap / (area + measured - overlap))
            if iou + EPS >= limits['roomIou']:
                fits[j] = iou
            details[i, j] = dict(id=rid, predictionId=pid, iou=iou,
                                 sourceArea=area, observedArea=measured, basis=basis)
        if len(hits) > 1:
            splits.append(rid)
        candidates.append(fits)
    matches, dup = assign(candidates, len(observed))
    result = {}
    for i, (rid, parts, area, basis) in enumerate(expected):
        j = matches.get(i)
        if j is None:
            best = max((rec for (idx, _), rec in details.items() if idx == i),
                       key=lambda x: x['iou'], default=None)
            result[rid] = dict(id=rid, sourceArea=area, basis=basis, predictionId=None,
                               bestOverlap=best, iou=None, boundaryError=None, holesCorrect=None)
            continue
        row = details[i, j]
        other = observed[j][1]
        row['boundaryError'], row['boundaryPass'] = _boundary(parts, other, limits['boundary'])
        row['holesCorrect'] = (len(parts) == len(other) and
                               (len(parts) == 1 or _boundary(parts[1:], other[1:], limits['boundary'])[1]))
        result[rid] = row
    return dict(items=result, splits=len(splits), merges=sum(v > 1 for v in merges),
                splitIds=splits, mergeIds=[observed[j][0] for j, v in enumerate(merges) if v > 1],
                duplicateIds=[observed[j][0] for j in sorted(dup)],
                boundaryErrors=sum(r.get('boundaryPass') is False for r in result.values()),
                holeErrors=sum(r.get('holesCorrect') is False for r in result.values()),
                matched=len(matches), duplicates=len(dup))
