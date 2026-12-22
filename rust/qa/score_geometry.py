"""Source-only v2 truth. Physical readiness, recognition and room shape are separate."""
from argparse import ArgumentParser
from collections import Counter, defaultdict
import json
import re
from math import cos, dist, hypot, isfinite, radians
from pathlib import Path
from statistics import mean
import sys

from score_connectivity import _clip_linear, _dot, _union, _unit
from score_material import (EPS, bar, box_polygon, clip, coverage, cross, duplicate_regions,
                            interval_union, placed_material, point, polygon,
                            span_polygons, subtract, union_area)
from score_openings import _optimal_assignment
from score_scans import labels, read_bound, read_json, write_report

VERSION = 'opt.truth.v2'
THRESHOLDS = dict(angleDeg=3, offset=1.5, thicknessRatio=.25, jamb=2, roomIou=.8, boundary=2)
PASS = .8
FAMILIES = ('walls', 'openings', 'clear', 'rooms', 'exteriors')


def _number(x, *, positive=False):
    if type(x) not in (int, float) or not isfinite(x) or x < 0 or positive and x == 0:
        raise ValueError('invalid distance, tolerance or scale')
    return x


def _ratio(n, d):
    return n / d if d else None


def _rows(data, key='id'):
    rows = sorted(data, key=lambda r: r[key])
    if any(not isinstance(r[key], str) or not r[key] for r in rows) or len({r[key] for r in rows}) != len(rows):
        raise ValueError(f'invalid or duplicate {key}')
    return rows


def _counts(annotated, exhaustive, n, predictions, matched, duplicates):
    return dict(marks=n if annotated else None, predictions=predictions,
                matched=matched if annotated else None,
                duplicates=duplicates if annotated else None,
                unmatched=predictions - matched if exhaustive else None,
                precision=_ratio(matched, predictions) if exhaustive else None,
                recall=_ratio(matched, n) if annotated else None)


def _match(candidates, size):
    """Maximize match count first, then geometric fit. Stable input order resolves ties."""
    bonus = (len(candidates) + 1) * 1_000_001
    weights = [{i: bonus + round(v * 1_000_000) for i, v in row.items()} for row in candidates]
    result = _optimal_assignment(weights, size)
    spare = {i for row in candidates for i in row} - set(result.values())
    return result, spare


def _frame(truth, pages):
    if truth['schema'] != VERSION or type(truth['page']) is not int or truth['page'] < 1:
        raise ValueError('invalid truth schema or page')
    labels(truth['sourceId'])
    if truth.get('unitStatus', 'unknown') not in ('known', 'unknown', 'conflicting'):
        raise ValueError('invalid unit status')
    if truth.get('unitStatus') == 'known':
        _number(truth['unitsToMillimeters'], positive=True)
    if not any(f in truth for f in FAMILIES):
        raise ValueError('no truth families')
    for page in pages:
        if type(page['pageNumber']) is not int or page['pageNumber'] != truth['page']:
            raise ValueError('wrong page')
        for key in ('width', 'height'):
            if key in page and abs(_number(page[key]) - pages[0][key]) > 1e-5:
                raise ValueError('inconsistent page frame')
        if 'sourceSha256' in truth and _digest(page.get('sourceSha256', truth['sourceSha256'])) != _digest(truth['sourceSha256']):
            raise ValueError('wrong source')
    a, b, c, d, e, f = truth.get('transform', [1, 0, 0, 1, 0, 0])
    scale = hypot(a, b)
    if (not all(map(isfinite, (a, b, c, d, e, f))) or scale <= EPS
            or abs(hypot(c, d) / scale - 1) > EPS or abs((a*c + b*d) / scale**2) > EPS):
        raise ValueError('truth requires a uniform, invertible similarity')
    crop = box_polygon(truth['crop']) if 'crop' in truth else None

    def apply(v):
        x, y = point(v)
        u, w = point((a*x + c*y + e, b*x + d*y + f))
        if crop and not (crop[0][0] - EPS <= u <= crop[2][0] + EPS and crop[0][1] - EPS <= w <= crop[2][1] + EPS):
            raise ValueError('mark outside declared frame')
        return u, w
    return apply, scale


def _line(row, fn=point):
    p, q = fn(row['start']), fn(row['end'])
    if dist(p, q) <= EPS:
        raise ValueError('zero-length segment')
    return p, q


def _at(a, unit, t):
    return a[0] + unit[0]*t, a[1] + unit[1]*t


def _subtract(length, filled):
    pos = 0.
    for start, end in _union(filled):
        if start > pos + EPS:
            yield pos, start
        pos = max(pos, end)
    if length > pos + EPS:
        yield pos, length


def _sources(rows, fn, scale):
    """Normalize face pairs to a center, remove only independently declared cuts."""
    result = []
    for row in rows:
        if row.get('curve'):
            raise ValueError('curved truth requires a different interval basis')
        if 'faces' in row:
            (a, b), (c, d) = [tuple(map(fn, pair)) for pair in row['faces']]
            if dist(a, c) > dist(a, d):
                c, d = d, c
            if dist(subtract(b, a), subtract(d, c)) > 1e-5 or abs(_dot(_unit(a, b), subtract(c, a))) > 1e-5:
                raise ValueError('faces must share perpendicular cap planes')
            t = _number(dist(a, c), positive=True)
            a, b = _at(a, subtract(c, a), .5), _at(b, subtract(d, b), .5)
        else:
            a, b = _line(row, fn)
            t = None if row.get('thickness') is None else _number(row['thickness'], positive=True) * scale
        u, length = _unit(a, b), dist(a, b)
        cuts = []
        for cut in row.get('cuts', ()):
            p, q = _line(cut, fn) if isinstance(cut, dict) else tuple(map(fn, cut))
            x, y = sorted(_dot(u, subtract(v, a)) for v in (p, q))
            if (x < -1e-5 or y > length + 1e-5 or y - x <= EPS
                    or any(abs(cross(u, subtract(v, a))) > 1e-5 for v in (p, q))):
                raise ValueError('off-axis or out-of-range wall cut')
            cuts.append((max(x, 0.), min(y, length)))
        spans = [(row['id'], _at(a, u, x), _at(a, u, y), t) for x, y in _subtract(length, cuts)]
        if not spans:
            raise ValueError('wall lacks marked solid material')
        result.append((row['id'], spans, [(bar(_at(a, u, x), _at(a, u, y), t)) for x, y in _union(cuts) if t]))
    return result



def _project(reference, prediction, limits):
    _, a, b, thickness = reference
    _, p, q, actual = prediction
    if thickness is not None and (actual is None or abs(thickness - actual) > limits['thicknessRatio'] * thickness + EPS):
        return None
    u = _unit(a, b)
    if abs(_dot(u, _unit(p, q))) + EPS < cos(radians(limits['angleDeg'])):
        return None
    base, v = subtract(p, a), subtract(q, p)
    lane = limits['offset']
    interval = _clip_linear((0., 1.), cross(u, base), cross(u, v), -lane, lane)
    if interval is None:
        return None
    x, y = sorted(_dot(u, base) + t*_dot(u, v) for t in interval)
    x, y = max(0., x), min(dist(a, b), y)
    return (x, y) if y > x + EPS else None


def _stages(scan, placement):
    ready, detected, withheld = [], [], []
    arcs = dict(detected=[], ready=[], withheld=[])
    reasons = {r['wallId']: r.get('reason') for r in scan.get('placementDecisions', ())}
    seen = set()
    for w in _rows(placement['barriers'], 'wallId'):
        if w.get('requiresReview'):
            continue
        for s in w['spans']:
            if s.get('curve'):
                arcs['ready'].append(w['wallId'])
                continue
            ready.append((w['wallId'], *_line(s), _number(w['thickness'], positive=True)))
    placed = {w[0] for w in ready}.union(arcs['ready'])
    for w in _rows(scan['walls']):
        if w.get('curve'):
            arcs['detected'].append(w['id'])
            if w['id'] not in placed:
                arcs['withheld'].append(w['id'])
            continue
        line = (w['id'], *_line(w), _number(w['thickness']))
        detected.append(line)
        seen.add(w['id'])
        if line[0] not in placed:
            withheld.append(line)
    for m in scan.get('withheldWalls', ()):
        w = m['wall']
        reasons.setdefault(w['id'], m.get('reason'))
        if w['id'] in seen:
            continue
        seen.add(w['id'])
        if not w.get('curve'):
            withheld.append((w['id'], *_line(w), _number(w['thickness'])))
        else:
            arcs['withheld'].append(w['id'])
    return dict(detected=detected, withheld=sorted(withheld), ready=ready), reasons, arcs


def _walls(sources, predictions, arcs, limits, annotated, exhaustive):
    candidates, marks, support = [], {}, defaultdict(list)
    for mark, pieces, _ in sources:
        total = covered = 0.
        ids = set()
        for ref in pieces:
            n = dist(*ref[1:3])
            total += n
            intervals, fits = [], {}
            for i, pred in enumerate(predictions):
                segment = _project(ref, pred, limits)
                if segment is None:
                    continue
                intervals.append(segment)
                ids.add(pred[0])
                length = dist(*pred[1:3])
                # Reproject only the qualifying axial intersection, measured on this prediction.
                axis = _unit(*ref[1:3])
                start = _dot(axis, subtract(pred[1], ref[1]))
                ratio = _dot(axis, _unit(*pred[1:3]))
                x, y = sorted((t - start) / ratio for t in segment)
                support[i].append((max(0., x), min(length, y)))
                fit = min((segment[1]-segment[0])/n, (y-x)/length)
                if fit + EPS >= PASS:
                    fits[i] = fit
            candidates.append(fits)
            covered += interval_union(intervals)
        marks[mark] = dict(length=total, covered=covered, fraction=min(1., covered/total),
                           passed=covered+EPS >= PASS*total, ids=sorted(ids))
    paired, duplicates = _match(candidates, len(predictions))
    stats = _counts(annotated, exhaustive, len(candidates), len(predictions)+len(arcs), len(paired), len(duplicates))
    total = sum(r['length'] for r in marks.values())
    covered = sum(r['covered'] for r in marks.values())
    stats.update(intervals=stats['marks'], marks=len(marks) if annotated else None,
                 passed=sum(r['passed'] for r in marks.values()) if annotated else None,
                 length=total if annotated else None, covered=covered if annotated else None,
                 fraction=_ratio(covered, total), items=marks,
                 curvedIds=arcs,
                 duplicateIds=[predictions[i][0] for i in sorted(duplicates)],
                 unmatchedIds=([p[0] for i, p in enumerate(predictions) if i not in paired.values()]
                               + arcs if exhaustive else None))
    return stats, support


def _material(page, exported):
    solids, strips = placed_material(page)
    if exported is None:
        return solids, strips
    actual = []
    for r in _rows(exported['materials']):
        g = r['geometry']
        owner = r['wallIds'][0] if len(r.get('wallIds', [])) == 1 else r['id']
        if g['kind'] == 'polygon':
            actual.append((owner, polygon(g['points'])))
        elif g['kind'] == 'circularStrip':
            actual.extend((owner, poly) for poly in span_polygons(g, g['thickness']))
        else:
            raise ValueError('unknown material geometry')
    return actual, strips


def _guards(rows, transform, scale, walls):
    for o in rows:
        if 'guardPolygon' in o:
            yield polygon(map(transform, o['guardPolygon']))
        elif 'guard' in o:
            yield polygon(map(transform, box_polygon(o['guard'])))
        else:
            t = o.get('thickness')
            if t is not None:
                t = _number(t, positive=True) * scale
            elif o.get('host') in walls:
                t = walls[o['host']][0][3]
            yield None if t is None else bar(*_line(o, transform), t)


def _intrusion(mask, solids):
    if not mask:
        return None
    return coverage(mask, solids)['unionArea']


def _falses(ready, arcs, support, guards, solids, strips, exhaustive):
    # Unlabeled material is unknown. Exact clear regions, explicit cuts and
    # unsupported ready portions are evaluated separately, with no spatial double credit.
    pieces = []
    unsupported = []
    for mask in guards:
        if mask is not None:
            pieces.extend((owner, part) for owner, poly in solids if (part := clip(poly, mask)))
    # On a partially annotated sheet extra geometry is unknown, even if two
    # such predictions overlap. Only compare independently supported owners.
    touched = {ready[idx][0] for idx in support}
    for owner, poly in duplicate_regions(strips if exhaustive else [s for s in strips if s[0] in touched]):
        pieces.append((owner, poly))
    if exhaustive:
        physical = {w[0] for w in ready}
        pieces.extend((owner, poly) for owner, poly in solids if owner in arcs or not physical)
        for idx, (wid, a, b, t) in enumerate(ready):
            axis = _unit(a, b)
            for x, y in _subtract(dist(a, b), support[idx]):
                unsupported.append((wid, y-x))
                pieces.append((wid, bar(_at(a, axis, x), _at(a, axis, y), t)))
    amounts = defaultdict(float)
    for owner, length in unsupported:
        amounts[owner] += length
    by_owner = defaultdict(list)
    for owner, piece in pieces:
        by_owner[owner].append(piece)
    items = [dict(id=k, area=union_area(polys), length=amounts[k] if exhaustive else None)
             for k, polys in sorted(by_owner.items())]
    known = exhaustive or any(g is not None for g in guards) or bool(pieces)
    return dict(count=len(items) if known else None, length=sum(amounts.values()) if exhaustive and not arcs else None,
                area=union_area([part for _, part in pieces]) if known else None,
                worst=max(items, key=lambda r: r['area'], default=None), items=items)


def _error(a, b, c, d):
    return min(max(dist(a, c), dist(b, d)), max(dist(a, d), dist(b, c)))


def _hosted(source, ready, target, placed, limits):
    # Native wall IDs are not annotation IDs. Both jambs need placed hosts in
    # the signed source lane, and their finite terminals must reach the jambs.
    host_ids = set(placed.get('placementHostWallIds', ()))
    matching = []
    for wall in ready:
        if wall[0] in host_ids and any(_project(ref, wall, limits) for ref in source):
            matching.append(wall)
    return bool(host_ids and {w[0] for w in matching} == host_ids and
                all(any(min(dist(p, a), dist(p, b)) <= limits['jamb'] + EPS
                        for _, a, b, _ in matching) for p in target))


def _connected(o, target, graph, tolerance):
    if not graph:
        return None
    nodes = {n['id']: point(n['position']) for n in graph['nodes']}
    links = [e for e in graph['edges'] if o['id'] in e.get('openingIds', ())]
    if not links or any(e['contributesWallMaterial'] for e in links):
        return False
    neighbors = defaultdict(set)
    for e in links:
        s, t = e['startNodeId'], e['endNodeId']
        neighbors[s].add(t)
        neighbors[t].add(s)
    tips = [k for k in neighbors if len(neighbors[k]) == 1]
    if len(tips) != 2 or any(len(v) > 2 for v in neighbors.values()):
        return False
    seen, todo = set(), [tips[0]]
    while todo:
        k = todo.pop()
        if k not in seen:
            seen.add(k)
            todo.extend(neighbors[k] - seen)
    adjacent = {i for e in graph['edges'] if e['contributesWallMaterial']
                for i in [e['startNodeId'], e['endNodeId']]}
    return (len(seen) == len(neighbors) and set(tips).issubset(adjacent)
            and _error(*target, *(nodes[k] for k in tips)) <= tolerance + EPS)


def _summary(items, preds, duplicates, annotated, exhaustive):
    used = {r['predictionId'] for r in items if r['typeCorrect']}
    out = _counts(annotated, exhaustive, len(items), len(preds), len(used), len(duplicates))
    out.update(items=items, duplicateIds=sorted(duplicates),
               unmatchedIds=[o['id'] for o in preds if o['id'] not in used] if exhaustive else None)
    for metric, key in [('typeCorrect', 'wrongType'), ('hostCorrect', 'hostErrors'),
                        ('connected', 'disconnected'), ('incidenceCorrect', 'adjacencyErrors'),
                        ('clear', 'blocked')]:
        assessed = [r for r in items if r[metric] is not None]
        out[key] = sum(not r[metric] for r in assessed) if annotated else None
        out[metric] = sum(r[metric] for r in assessed) if annotated else None
        out[metric+'Assessed'] = len(assessed) if annotated else None
    out['located'] = sum(r['predictionId'] is not None for r in items) if annotated else None
    return out


def _openings(marks, fn, masks, solids, walls, ready, placement, rooms, limits, annotated, exhaustive):
    pred = _rows(placement['openings'])
    rows = []
    weights, errors = [], {}
    threshold = limits['jamb']
    for i, mark in enumerate(marks):
        if mark['kind'] not in ('Door', 'Window'):
            raise ValueError('unrecognized source opening type')
        target = _line(mark, fn)
        fits = {}
        for j, opener in enumerate(pred):
            p = opener.get('placementThreshold') or opener
            gap = _error(*target, *_line(p))
            if gap > threshold + EPS:
                continue
            errors[i, j] = gap
            if opener['kind'] == mark['kind']:
                fits[j] = 1 / (1 + gap)
        weights.append(fits)
    assigned, duplicates = _match(weights, len(pred))
    # Reserve correct pairings first. A wrong-type coincidence is diagnostic only.
    alternate = [{j: 1/(1+errors[i, j]) for j in range(len(pred))
                  if (i, j) in errors and i not in assigned and j not in assigned.values()}
                 for i in range(len(marks))]
    mismatches, _ = _match(alternate, len(pred))
    associations = {r['openingId']: r for r in (placement.get('placementRoomReconstruction') or {}).get('doorConnections', ())}
    for i, (o, mask) in enumerate(zip(marks, masks, strict=True)):
        target = _line(o, fn)
        idx = assigned.get(i, mismatches.get(i))
        hit = pred[idx] if idx is not None else None
        name = hit['id'] if hit else None
        area = _intrusion(mask, solids)
        host = None
        if 'host' in o:
            if o['host'] not in walls:
                raise ValueError('unknown source host')
            host = bool(hit and _hosted(walls[o['host']], ready, target, hit, limits))
        incidence = None
        if 'incidentRooms' in o:
            expected = {rooms[r]['predictionId'] for r in o['incidentRooms']}
            incident = associations.get(name)
            incidence = bool(incident and None not in expected and expected == set(incident['roomIds']))
            if incident and o.get('exterior') is not None:
                outside = any(s['kind'] == 'Exterior' for s in incident.get('sides', ()))
                incidence &= outside == o['exterior']
        connected = _connected(hit, target, placement.get('wallGraph'), threshold) if hit else None
        rows.append(dict(id=o['id'], kind=o['kind'], predictionId=name,
                         typeCorrect=None if not hit else hit['kind'] == o['kind'],
                         jambError=errors.get((i, idx)), hostCorrect=host, connected=connected,
                         incidenceCorrect=incidence, clear=area <= EPS if area is not None else None,
                         intrusionArea=area))
    def group(kind):
        return _summary([r for r in rows if not kind or r['kind'] == kind],
                        [p for p in pred if not kind or p['kind'] == kind],
                        {pred[i]['id'] for i in duplicates if not kind or pred[i]['kind'] == kind},
                        annotated, exhaustive)
    return group(None), group('Door'), group('Window')


def _areas(rows, observed, transform, limits, annotated, exhaustive):
    from geometry_rooms import evaluate
    predictions = _rows(observed)
    result = evaluate(rows, predictions if annotated else [], transform, limits, _match)
    used = {item['predictionId'] for item in result['items'].values()}
    result.update(_counts(annotated, exhaustive, len(rows), len(predictions),
                          result['matched'], result['duplicates']))
    result['unmatchedIds'] = [p['id'] for p in predictions if p['id'] not in used] if exhaustive else None
    if not annotated:
        for field in ('splits', 'merges', 'holeErrors', 'boundaryErrors'):
            result[field] = None
    return result


def _failures(report, reasons):
    failed = []

    def record(family, mark, failures, **detail):
        if failures:
            failed.append(dict(family=family, id=mark, earliest=failures[0], later=failures[1:], **detail))

    walls = report['walls']
    for key, ready in walls['ready']['items'].items():
        detected = walls['detected']['items'][key]
        withheld = walls['withheld']['items'][key]
        if ready['passed']:
            continue
        issues = []
        if not detected['passed']:
            issues.append('detection_incomplete' if detected['ids'] else 'no_detection')
        if withheld['ids']:
            issues.append('withheld')
        issues.append('placement_incomplete' if ready['ids'] else 'no_placement')
        record('walls', key, issues, detectedIds=detected['ids'], readyIds=ready['ids'],
               withheldReasons={k: reasons.get(k) for k in withheld['ids']})
    for row in report['openings']['items']:
        issues = ['no_jamb_pair'] if not row['predictionId'] else []
        for attr, issue in [('typeCorrect', 'wrong_type'), ('hostCorrect', 'missing_host'),
                            ('clear', 'obstructed'), ('connected', 'disconnected'),
                            ('incidenceCorrect', 'wrong_adjacency')]:
            if row[attr] is False:
                issues.append(issue)
        record('openings', row['id'], issues)
    for key in ('rooms', 'exteriors'):
        family = report[key]
        for mark, item in family['items'].items():
            pred = item['predictionId'] or (item.get('bestOverlap') or {}).get('predictionId')
            issues = [reason for test, reason in (
                (mark in family['splitIds'], 'split'), (pred in family['mergeIds'], 'merged'),
                (not item['predictionId'], 'no_overlap_match'),
                (item.get('holesCorrect') is False, 'wrong_holes'),
                (item.get('boundaryPass') is False, 'boundary_drift')) if test]
            record(key, mark, issues)
    for row in report['clear']['items']:
        if not row['clear']:
            record('clear', row['id'], ['obstructed'])
    return failed


def score_page(truth, scan_page, placement_page, material_page=None):
    """Score in the exported page frame. Missing labels never imply a negative."""
    inputs = [scan_page, placement_page]
    if material_page is not None:
        inputs.append(material_page)
    transform, scale = _frame(truth, inputs)
    limits = {**THRESHOLDS, **truth.get('tolerances', {})}
    if (limits.keys() != THRESHOLDS.keys() or any(_number(v) < 0 for v in limits.values())
            or limits['angleDeg'] >= 90 or not 0 < limits['roomIou'] <= 1 or limits['thicknessRatio'] >= 1):
        raise ValueError('invalid truth tolerances')
    rows, scope, uncertainty = {}, {}, {}
    for field in FAMILIES:
        declared = truth.get('scope', 'partial')
        if isinstance(declared, dict):
            declared = declared.get(field, 'partial')
        if declared not in ('partial', 'exhaustive'):
            raise ValueError('invalid scope')
        all_rows = _rows(truth.get(field, []))
        rows[field] = [r for r in all_rows if not r.get('uncertain')]
        uncertainty[field] = [r['id'] for r in all_rows if r.get('uncertain')]
        if field in truth and (rows[field] or not all_rows):
            scope[field] = 'partial' if uncertainty[field] else declared
    if not scope:
        raise ValueError('all labels are uncertain')

    def evidence(field):
        return field in scope, scope.get(field) == 'exhaustive'

    stages, reasons, arcs = _stages(scan_page, placement_page)
    solids, strips = _material(placement_page, material_page)
    sources = _sources(rows['walls'], transform, scale)
    walls = {key: pieces for key, pieces, _ in sources}
    limits_by_stage = {}
    for key, predicted in stages.items():
        stats, segments = _walls(sources, predicted, arcs[key], limits, *evidence('walls'))
        if key == 'ready':
            support = segments
        limits_by_stage[key] = stats
    # Compare the ready material with signed negative regions independently of recognition.
    masks = list(_guards(rows['openings'], transform, scale, walls))
    regions = [polygon(map(transform, r['polygon'])) for r in rows['clear']]
    clear_rows = []
    for r, mask in zip(rows['clear'], regions, strict=True):
        area = _intrusion(mask, solids)
        clear_rows.append(dict(id=r['id'], clear=area <= EPS, intrusionArea=area))
    blocked = sum(not r['clear'] for r in clear_rows)
    clear = dict(marks=len(clear_rows) if 'clear' in scope else None,
                 blocked=blocked if 'clear' in scope else None, items=clear_rows)
    cut_masks = [mask for _, _, cuts in sources for mask in cuts]
    false = _falses(stages['ready'], arcs['ready'], support, masks + regions + cut_masks, solids,
                    strips, scope.get('walls') == 'exhaustive')
    room_rows = (placement_page.get('placementRoomReconstruction') or {}).get('rooms', [])
    exterior_rows = (placement_page.get('placementExteriorReconstruction') or {}).get('boundaryCandidates', [])
    rooms = _areas(rows['rooms'], room_rows, transform, limits, *evidence('rooms'))
    exteriors = _areas(rows['exteriors'], [r for r in exterior_rows if r['closed']],
                       transform, limits, *evidence('exteriors'))
    observations = []
    for row in rows['openings']:
        mark = row.copy()
        if mark.get('host') in uncertainty['walls']:
            mark.pop('host')
        if any(k in uncertainty['rooms'] for k in mark.get('incidentRooms', [])):
            mark.pop('incidentRooms')
        observations.append(mark)
    openings, doors, windows = _openings(observations, transform, masks, solids, walls, stages['ready'],
                                         placement_page, rooms['items'], limits, *evidence('openings'))
    rooms['adjacencyErrors'] = openings['adjacencyErrors'] if openings['incidenceCorrectAssessed'] else None
    false['blocked'] = openings['blocked'] if openings['clearAssessed'] else None
    false['blockedCuts'] = sum(_intrusion(c, solids) > EPS for c in cut_masks)
    route = (scan_page.get('pdfInput') or {}).get('route') or truth.get('route', 'unknown')
    result = dict(sourceId=truth['sourceId'], planId=labels(truth.get('planId', truth['sourceId'])),
                  sourceSha256=truth.get('sourceSha256'), page=truth['page'], route=labels(route),
                  unitStatus=truth.get('unitStatus', 'unknown'), tolerances=limits, scope=scope,
                  missing=[k for k in FAMILIES if k not in scope], uncertain=uncertainty,
                  materialBasis='export' if material_page is not None else 'placement',
                  walls=limits_by_stage, clear=clear, falseMaterial=false, openings=openings,
                  doors=doors, windows=windows, rooms=rooms, exteriors=exteriors)
    result['failures'] = _failures(result, reasons)
    scored = [limits_by_stage['ready'], openings, rooms, exteriors]
    ready = limits_by_stage['ready']
    result['passed'] = (not result['failures'] and not false['count']
                        and (scope.get('walls') != 'exhaustive' or ready['intervals'] == ready['matched']) and
                        all(not x['duplicates'] and not x['unmatched'] for x in scored))
    return result


def _series(report):
    yield from report['walls'].items()
    for key in ('openings', 'doors', 'windows', 'rooms', 'exteriors', 'clear'):
        yield key, report[key]


def _aggregate(reports):
    fields = defaultdict(list)
    for report in reports:
        for key, row in _series(report):
            if row['marks'] is not None:
                fields[key].append(row)
    counts = {}
    for key in ('detected', 'withheld', 'ready', 'openings', 'doors', 'windows', 'rooms', 'exteriors', 'clear'):
        rows = fields[key]
        result = counts[key] = dict(annotatedPages=len(rows))
        for metric in ('marks', 'intervals', 'predictions', 'passed', 'matched', 'duplicates',
                       'unmatched', 'blocked', 'located', 'wrongType', 'hostErrors', 'disconnected',
                       'adjacencyErrors', 'splits', 'merges', 'holeErrors', 'boundaryErrors',
                       'length', 'covered'):
            values = [r[metric] for r in rows if r.get(metric) is not None]
            if values:
                result[metric] = sum(values)
        if key == 'clear':
            result['clearRate'] = _ratio(result.get('marks', 0)-result.get('blocked', 0), result.get('marks'))
            continue
        full = [r for r in rows if r['unmatched'] is not None]
        result['exhaustivePages'] = len(full)
        result['precision'] = _ratio(sum(r['matched'] for r in full), sum(r['predictions'] for r in full))
        result['recall'] = _ratio(result.get('matched'), result.get('intervals', result.get('marks')))
        if key in ('detected', 'withheld', 'ready'):
            result['fraction'] = _ratio(result.get('covered'), result.get('length'))
            result['passRate'] = _ratio(result.get('passed'), result.get('marks'))
    return counts


def _summarize(reports):
    by_plan = defaultdict(list)
    false = {}
    for r in reports:
        by_plan[r['planId']].append(r)
    plans = {k: _aggregate(v) for k, v in sorted(by_plan.items())}
    totals = _aggregate(reports)
    macro = {}
    for field, row in totals.items():
        macro[field] = {}
        for metric in ('precision', 'recall', 'fraction', 'passRate', 'clearRate'):
            if metric in row:
                values = [p[field][metric] for p in plans.values() if p[field][metric] is not None]
                macro[field][metric] = mean(values) if values else None
                macro[field][metric+'Plans'] = len(values)
    failures = Counter()
    affected = defaultdict(set)
    for r in reports:
        for item in r['failures']:
            failures[item['earliest']] += 1
            affected[item['earliest']].add(r['planId'])
    for metric in ('count', 'area', 'length', 'blocked'):
        values = [r['falseMaterial'][metric] for r in reports if r['falseMaterial'][metric] is not None]
        false[metric] = sum(values) if values else None
    false['worst'] = max((dict(r['falseMaterial']['worst'], sourceId=r['sourceId'], page=r['page'])
                          for r in reports if r['falseMaterial']['worst']), key=lambda x: x['area'], default=None)
    return dict(pages=len(reports), plans=len(plans), passed=sum(r['passed'] for r in reports),
                counts=totals, macroByPlan=macro, falseMaterial=false,
                missing={k:sum(k in r['missing'] for r in reports) for k in FAMILIES},
                earliest=[dict(reason=k, marks=n, plans=len(affected[k])) for k,n in failures.most_common()])


def summarize(scores):
    """Preserve plan weighting within each route. Every undefined ratio is null."""
    rows = sorted(scores, key=lambda r: (r['sourceId'], r['page']))
    if not rows or len({(r['sourceId'], r['page']) for r in rows}) != len(rows):
        raise ValueError('empty report or duplicate source page')
    result = _summarize(rows)
    result['routes'] = {route:_summarize([r for r in rows if r['route'] == route])
                        for route in sorted({r['route'] for r in rows})}
    return result


def _digest(value):
    if not isinstance(value, str) or not re.fullmatch('[0-9a-fA-F]{64}', value):
        raise ValueError('invalid SHA-256')
    return value.lower()


def _bound_page(data, truth):
    if data.get('sourceSha256') is not None and _digest(data['sourceSha256']) != truth['sourceSha256']:
        raise ValueError('source digest mismatch')
    candidates = [p for p in data['pages'] if p['pageNumber'] == truth['page']]
    if len(candidates) != 1:
        raise ValueError('expected exactly one matching page')
    return candidates[0]


def score_manifest(path):
    manifest = read_json(path)
    if manifest['schema'] != VERSION:
        raise ValueError('wrong scoring manifest')
    rows = []
    for case in manifest['cases']:
        def read(key):
            return read_bound(path.parent / case[key], _digest(case['sha256'][key]))
        truth = read('truth')
        labels(truth['sourceId'])
        truth['sourceSha256'] = _digest(truth['sourceSha256'])
        scan = read('scan')
        if _digest(scan['sourceSha256']) != truth['sourceSha256']:
            raise ValueError('wrong scan source')
        outputs = [scan, read('placement')]
        if 'material' in case:
            outputs.append(read('material'))
        row = score_page(truth, *[_bound_page(data, truth) for data in outputs])
        row['sha256'] = {k: _digest(case['sha256'][k]) for k in
                         ('truth', 'scan', 'placement', 'material') if k in case}
        rows.append(row)
    rows.sort(key=lambda row: (row['sourceId'], row['page']))
    return dict(schema=VERSION, passThreshold=PASS, summary=summarize(rows), pages=rows)


def main(argv=None):
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('report', type=Path)
    parser.add_argument('--strict', action='store_true', help='fail on any scored placement error')
    args = parser.parse_args(argv)
    try:
        report = score_manifest(args.manifest)
        # Validate serializability before creating a report.
        json.dumps(report, allow_nan=False)
        write_report(args.report, report)
    except (KeyError, OSError, TypeError, ValueError, ArithmeticError, IndexError) as error:
        print(f'Invalid QA input or output ({error})', file=sys.stderr)
        return 2
    return int(args.strict and not all(row['passed'] for row in report['pages']))


if __name__ == '__main__':
    sys.exit(main())
