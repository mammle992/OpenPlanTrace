"""Audit placement graph geometry, aperture incidence and review rooms on saved exports."""
from argparse import ArgumentParser
from collections import Counter, defaultdict
from math import atan2, ceil, cos, degrees, dist, isfinite, log, pi, sin, tau
from pathlib import Path
import re
from statistics import median

from score_connectivity import (_dot, _polygon_clip, _segments, _simple, _union, _unit)
from score_material import (bar, coverage, cross, interval_union, placed_material, point, polygon,
                            signed_area, subtract)
from score_scans import keyed, page_exports, read_bound, read_json, replay_binding, write_report


EPS = 1e-7  # PDF points. Numerical allowance only, never a physical snap tolerance.
STOCK = "authored_exterior_stock_terminal_threshold_no_material"
FRAMED = "source_bounded_framed_door_threshold"
BATT = "authored_batt_rough_opening_threshold_no_material"
GLAZING = "signed_batt_corner_glazing_return_no_material"
RETURN = "continuous_perpendicular_frame_returns_no_material"
ENDS = ("startNodeId", "endNodeId")


def pair(row):
    return point(row["start"]), point(row["end"])


def endpoints(nodes, edge):
    return tuple(point(nodes[edge[key]]["position"]) for key in ENDS)


def intervals_match(before, after):
    """Compare unions, and detect a repeated physical interval in the graph."""
    extra = sum(b-a for a, b in after) - interval_union(after)
    first, second = _union(before), _union(after)
    return (extra <= EPS and len(first) == len(second)
            and all(dist(a, b) <= EPS for a, b in zip(first, second)))


def subsegment(pts, proof):
    """A proved link may be trimmed to the measured face, never lengthened."""
    a, b = proof
    return all(dist(p, a) + dist(p, b) <= dist(a, b) + EPS
               and abs(cross(subtract(p, a), _unit(a, b))) <= EPS for p in pts)


def component_sizes(incidence, edges):
    """Count distinct represented walls per connected group, including logical links."""
    neighbors = defaultdict(set)
    for edge in edges:
        a, b = (edge[k] for k in ENDS)
        neighbors[a].add(b)
        neighbors[b].add(a)
    remaining = set(neighbors)
    sizes = []
    while remaining:
        queue, owners = [remaining.pop()], set()
        while queue:
            node = queue.pop()
            owners.update(incidence[node])
            next_nodes = neighbors[node] & remaining
            queue.extend(next_nodes)
            remaining.difference_update(next_nodes)
        sizes.append(len(owners))
    return sorted(sizes, reverse=True)


def check_axis(wall, barrier, edges, frames):
    """Verify finite solid and portal intervals separately in the effective axis frame."""
    if wall.get("curve"):
        # A chord is never a substitute for an arc. Keep curves out of straight metrics.
        return "curved"
    a, b = pair(wall["centerLine"])
    axis = _unit(a, b)
    length = dist(a, b)

    def station(p):
        delta = subtract(p, a)
        return _dot(delta, axis), abs(cross(delta, axis))

    def interval(pts):
        return tuple(sorted(station(p)[0] for p in pts))

    solids = [interval(pair(span)) for span in barrier["spans"]]
    expected, observed = defaultdict(list), defaultdict(list)
    for cut in wall["openingIntervals"]:
        key = frames.get(cut["openingId"], cut["openingId"])
        expected[key].append((length * cut["start"], length * cut["end"]))
    bodies = []
    if any(station(p)[1] > EPS for span in barrier["spans"] for p in pair(span)):
        return "off_axis_barrier"
    for segment, ids in edges:
        if any(station(p)[1] > EPS for p in segment):
            return "off_axis_edge"
        if ids:
            for key in ids:
                observed[key].append(interval(segment))
        else:
            bodies.append(interval(segment))
    if not intervals_match(solids, bodies):
        return "solid_mismatch"
    if expected.keys() != observed.keys() or any(
            not intervals_match(expected[k], observed[k]) for k in expected):
        return "portal_mismatch"
    if not intervals_match([(0., length)], [interval(pts) for pts, _ in edges]):
        return "incomplete_or_repeated_axis"
    return "exact"


def paint_evidence(link, nodes, walls, barriers, raw, ink, visible, remnants, observed, decisions):
    """Rebuild a terminal-to-host proof in the contact's local frame from native paths."""
    a, b = endpoints(nodes, link)
    depth = dist(a, b)
    if depth <= EPS:
        return False
    direction = _unit(a, b)
    stem, host = link["materialWallIds"]
    half, back = (barriers[k]["thickness"] * .5 for k in (stem, host))
    gap = depth - back
    if (half <= EPS or gap <= EPS or gap > back + EPS
            or any(walls[k].get("body") != "FilledBody" or walls[k].get("curve")
                   or len(walls[k].get("sourceIds", ())) != 1 for k in (stem, host))):
        return False
    for key in (stem, host):
        source, decision = observed.get(key), decisions.get(key)
        if (not source or decision != walls[key]["decision"]
                or source.get("curve") or source.get("body") != "FilledBody"
                or source.get("sourceIds") != walls[key]["sourceIds"]
                or source.get("thickness") != barriers[key]["thickness"]
                or pair(decision.get("placementExtent") or source) != pair(walls[key]["centerLine"])):
            return False
    origins = [walls[k]["sourceIds"][0] for k in (stem, host)]
    sources = link["sourceIds"]
    if (len(origins) != len(set(origins)) or set(origins)-set(sources)
            or len(sources) != len(set(sources)) or set(sources)-ink.keys()):
        return False
    layers = {ink[key].get("layer") for key in origins}
    if any(not layer or not any(word in layer.lower() for word in ("wall", "vegg", "mur", "partition"))
           for layer in layers):
        return False

    def frame(p):
        delta = subtract(point(p), a)
        return cross(direction, delta), _dot(delta, direction)

    stem_axis, host_axis = (sorted(map(frame, pair(walls[k]["centerLine"]))) for k in (stem, host))
    if (not any(dist(p, (0., 0.)) <= EPS for p in stem_axis)
            or any(abs(x) > EPS or y > EPS for x, y in stem_axis)
            or any(abs(y-depth) > EPS for _, y in host_axis)
            or host_axis[0][0] >= -half - EPS or host_axis[1][0] <= half + EPS):
        return False
    # A door or window crossing even the side of the proof forbids this contact.
    guard = [(-half, 0.), (half, 0.), (half, depth), (-half, depth)]
    for op in raw.get("openings", ()):
        if _polygon_clip(*map(frame, pair(op)), guard):
            return False
    exterior = raw["exteriorConnections"]
    original_nodes = keyed(exterior["nodes"], "id")
    for edge in exterior["edges"]:
        if edge["kind"] == "Wall" and edge["wallIds"] in ([stem], [host]):
            continue
        if _polygon_clip(*map(frame, endpoints(original_nodes, edge)), guard):
            return False
    cap, strips = False, []
    for key in sources:
        path = ink[key]
        shape = path["shape"]
        if (path.get("layer") not in layers
                or path.get("layerCategoryOverride") not in (None, "Wall")):
            return False
        if shape["kind"] == "line":
            pts = sorted(map(frame, pair(shape)))
            if (cap or key in origins or path["layer"] != ink[origins[0]]["layer"]
                    or not (path.get("strokeWidth") or 0.) > 0
                    or max(map(dist, pts, [(-half, 0.), (half, 0.)])) > EPS):
                return False
            cap = True
            continue
        if (shape["kind"] != "polyline" or not shape.get("filled") or not shape.get("closed")
                or (key not in visible and key not in remnants)):
            return False
        # A partial, still visible path can be shorter than its source. Verify
        # the original too so a forged remnant cannot extend the authored ink.
        original = None
        polygons = (shape["points"], remnants[key]) if key in remnants else (shape["points"],)
        for polygon in polygons:
            pts = list(map(frame, polygon))
            if pts and pts[0] == pts[-1]:
                pts.pop()
            if len(pts) != 4:
                return False
            x, y = zip(*pts)
            lo, hi = min(y), max(y)
            width = max(x)-min(x)
            if (min(x) > -half + EPS or max(x) < half - EPS or hi-lo <= EPS
                    or any(min(abs(s-min(x)), abs(s-max(x))) > EPS
                           or min(abs(t-lo), abs(t-hi)) > EPS for s, t in pts)
                    or abs(abs(signed_area(pts)) - width*(hi-lo)) > EPS):
                return False
            if original and (min(x) < original[0]-EPS or max(x) > original[1]+EPS
                             or lo < original[2]-EPS or hi > original[3]+EPS):
                return False
            original = (min(x), max(x), lo, hi)
        if key == origins[0]:
            if abs(width-2*half) > EPS or abs(hi) > EPS:
                return False
        elif key == origins[1]:
            if abs(lo-gap) > EPS or abs(hi-depth-back) > EPS:
                return False
        elif key in walls[host]["decision"]["supportSourceIds"]:
            strips.append((lo, hi))
        else:
            return False
    strips.sort()
    if not strips or (strips[0][0] < -EPS) != cap:
        return False
    return (all(hi > EPS for _, hi in strips)
            and intervals_match([(0., gap)], [(max(0., lo), hi) for lo, hi in strips]))


def signed_return(door, tips, ink, width):
    """Check the signed quarter swing and jamb marks independently of the two hosts."""
    ids = door.get("sourceIds",[])
    swings = door.get("swingObservations",[])
    if (not ids or set(ids)-ink.keys() or len(swings)!=1 or width<=0
            or door.get("kind")!="Door" or door.get("operation")!="Hinged"):
        return False
    swing = swings[0]
    arc_id = swing.get("arcSourceId")
    leaves = swing.get("openLeafSourceIds",[])
    if arc_id not in ids or not leaves or set(leaves)-set(ids):
        return False
    arc = ink[arc_id]["shape"]
    radius = arc.get("radius",0.)
    layer = ink[arc_id].get("layer")
    if (not layer or arc.get("kind")!="arc" or radius<=0 or abs(abs(arc["sweep"])-1.57079632679)>.01
            or not .85*dist(*tips) <= radius < dist(*tips)
            or door.get("hinge")!=arc["center"] or swing.get("hinge")!=arc["center"]):
        return False
    hinge,open_tip,closed = (point(swing[k]) for k in ("hinge","openTip","closedTip"))
    ordered = sorted(tips,key=lambda p:dist(p,hinge))
    if (dist(hinge,ordered[0])>width or dist(closed,ordered[1])>width
            or max(abs(dist(hinge,t)-radius) for t in (open_tip,closed))>radius*.01
            or abs(_dot(_unit(hinge,open_tip),_unit(hinge,closed)))>.01):
        return False
    rows = [ink[i]["shape"] for i in ids if ink[i].get("layer")==layer]
    lines = [pair(q) for q in rows if q["kind"]=="line"]
    signs = [q["value"].strip() for q in rows if q["kind"]=="text" and dist(point(q["at"]),hinge)<radius*1.5]
    if (not any(re.fullmatch(r"(?:[A-Z]{0,2}D)[- 0-9]*",v,re.I) for v in signs)
            or not any(re.fullmatch(r"\d{1,2}\s*[x×]\s*\d{2}",v,re.I) for v in signs)):
        return False
    if not any(ink[k]["shape"]["kind"]=="line" and min(
            max(dist(a,hinge),dist(b,open_tip)) for a,b in [pair(ink[k]["shape"]),pair(ink[k]["shape"])[::-1]])
            <= radius*.01 for k in leaves):
        return False
    axis = _unit(*tips)
    for tip in tips:
        spans = []
        for seg in lines:
            u,v = [subtract(p,tip) for p in seg]
            if max(abs(_dot(axis,u)),abs(_dot(axis,v))) < width*.001:
                a,b = sorted((cross(axis,u),cross(axis,v)))
                if min(width/2,b)>max(-width/2,a):
                    spans.append((max(-width/2,a),min(width/2,b)))
        if interval_union(spans)<width*.999:
            return False
    return True


def short_swing_links(page, raw):
    """Check hinged placement-only links against painted or insulated wall ends."""
    graph = page["wallGraph"]
    exterior = page["exteriorConnections"]["edges"]
    external = {e["id"] for e in exterior}
    already = {k for e in exterior if e["kind"].endswith("Threshold") for k in e["openingIds"]}
    links = [e for e in graph["edges"] if e.get("connectionKind") == "DoorThreshold"
             and e.get("connectionId") and e["connectionId"] not in external]
    if not raw or not links:
        return {}
    nodes = keyed(graph["nodes"], "id")
    doors = keyed(page["openings"], "id")
    walls = keyed(page["walls"], "wallId")
    barriers = keyed(page["barriers"], "wallId")
    originals = keyed(raw["openings"], "id")
    stock = keyed(raw["walls"], "id")
    decisions = keyed(raw["placementDecisions"], "wallId")
    ink = keyed(raw["primitives"], "id")
    visible = set(raw.get("placementPaintIds") or ()) | set(raw.get("placementPolygonPaintIds") or ())
    names, uses, incident = Counter(), Counter(), defaultdict(list)
    for e in graph["edges"]:
        names[e.get("connectionId")] += 1
        uses.update(e["openingIds"])
        for field in ENDS:
            incident[e[field]].append(e)

    def insulated(e, door, key):
        proof = door.get("physicalJambs") or {}
        hosts = e.get("materialWallIds", [])
        if (proof.get("revision") != 3 or door.get("operation") != "Hinged"
                or key not in originals or any(door.get(f) != v for f, v in originals[key].items())
                or not proof.get("originalStart") or not proof.get("originalEnd")
                or not door.get("placementThreshold") or e["wallIds"]
                or e.get("contributesWallMaterial") is not False
                or len(hosts) != 2 or len(set(hosts)) != 2 or hosts != door["placementHostWallIds"]
                or any(k not in index for k in hosts for index in (walls, barriers, stock, decisions))):
            return False
        leaf = dict(door, start=proof["originalStart"], end=proof["originalEnd"])
        if not measured_door(door, leaf, ink):
            return False
        tips = endpoints(nodes, e)
        width = barriers[hosts[0]]["thickness"]
        if (tips != pair(door["placementThreshold"]) or dist(*tips) <= EPS or width <= EPS
                or not any(decisions[k].get("openingIds") == [key]
                           and decisions[k].get("supportWallIds") == [hosts[1-i]]
                           for i, k in enumerate(hosts))):
            return False
        for i, (name, jamb, frame) in enumerate(zip(hosts, tips, pair(door), strict=True)):
            body, wall, decision, boundary = stock[name], walls[name], decisions[name], barriers[name]
            effective = decision.get("placementExtent") or body
            neighbors = incident[e[ENDS[i]]]
            if (len(neighbors) != 2 or not any(t["wallIds"] == [name] and not t["openingIds"]
                    and t.get("contributesWallMaterial") is True for t in neighbors)
                    or decision != wall["decision"] or decision["status"] != "Ready"
                    or decision.get("reason") != "source_bounded_insulated_partition"
                    or body.get("curve") or wall.get("curve") or wall["openingIntervals"]
                    or boundary["requiresReview"] or len(boundary["spans"]) != 1
                    or pair(effective) != pair(wall["centerLine"]) or pair(effective) != pair(boundary["spans"][0])
                    or boundary["thickness"] != effective["thickness"] or abs(boundary["thickness"]-width) > EPS
                    or jamb not in pair(effective)
                    or not set(decision["supportSourceIds"]).intersection(proof["capSourceIds"])):
                return False
            axis = _unit(jamb, tips[1-i])
            delta = subtract(frame, jamb)
            if (abs(_dot(delta, axis)) > EPS or abs(cross(delta, axis)) > .2*width
                    or any(abs(cross(axis, subtract(p, jamb))) > EPS or _dot(axis, subtract(p, jamb)) > EPS
                           for p in pair(effective))):
                return False
        return coverage(bar(*tips, width), placed_material(page)[0])["unionArea"] <= EPS

    def returned(e, door, key):
        hosts = e.get("materialWallIds",[])
        if (key not in originals or any(door.get(k)!=v for k,v in originals[key].items())
                or len(set(hosts))!=2 or len(hosts)!=2 or hosts!=door.get("placementHostWallIds")
                or hosts!=door.get("hostWallIds") or door.get("hostWallId")!=hosts[0]
                or not door.get("placementThreshold") or e["wallIds"] or not door.get("requiresReview")
                or e.get("contributesWallMaterial") is not False
                or any(k not in index for k in hosts for index in (stock,decisions,walls,barriers))
                or "source_bounded_interior_return" not in [decisions[k]["reason"] for k in hosts]):
            return False
        tips = endpoints(nodes,e)
        width = stock[hosts[0]]["thickness"]
        if (pair(door["placementThreshold"]) != tips or dist(*tips)<=EPS
                or not signed_return(door,tips,ink,width)):
            return False
        for i,name in enumerate(hosts):
            body,wall,boundary = stock[name],walls[name],barriers[name]
            if (decisions[name]!=wall["decision"] or decisions[name]["status"]!="Ready"
                    or body["body"]!="FilledBody" or body.get("curve") or wall["openingIntervals"]
                    or len(body["sourceIds"])!=1 or body["sourceIds"]!=wall["sourceIds"]
                    or body["sourceIds"][0] not in door["sourceIds"] or body["sourceIds"][0] not in visible
                    or abs(body["thickness"]-width)>EPS or boundary["thickness"]!=body["thickness"]
                    or len(boundary["spans"])!=1 or pair(boundary["spans"][0])!=pair(body)
                    or pair(wall["centerLine"])!=pair(body) or tips[i] not in pair(body)
                    or not any(t["wallIds"]==[name] and t["contributesWallMaterial"]
                               and not t["openingIds"] for t in incident[e[ENDS[i]]])):
                return False
            axis = _unit(tips[i],tips[1-i])
            shift = subtract(pair(door)[i],tips[i])
            if (abs(_dot(axis,shift))>EPS or abs(cross(axis,shift))>width*.001
                    or any(_dot(subtract(p,tips[i]),axis)>EPS or abs(cross(subtract(p,tips[i]),axis))>EPS
                           for p in pair(body))):
                return False
            paint = ink[body["sourceIds"][0]]["shape"]
            if paint["kind"]!="polyline" or not paint.get("closed") or not paint.get("filled"):
                return False
            cover = coverage(bar(*pair(body),width),[(name,polygon(paint["points"]))])
            if cover["regionArea"]-cover["unionArea"]>EPS:
                return False
        return coverage(bar(*tips,width),placed_material(page)[0])["unionArea"]<=EPS

    def proved(e, door, key):
        if door.get("evidence") == "WallGapSwing":
            return returned(e,door,key)
        if door.get("evidence") == "FiniteJambSwing":
            return insulated(e, door, key)
        hosts = e.get("materialWallIds", [])
        signed = originals.get(key)
        if (not signed or door.get("evidence") != "AuthoredShortSwingDoor"
                or door["kind"] != "Door" or door.get("operation") != "Hinged"
                or any(door.get(f) != signed.get(f) for f in ("kind", "evidence", "operation", "sourceIds",
                       "swingObservations", "start", "end", "hinge", "hostWallId", "hostWallIds"))
                or not door.get("placementThreshold") or e["wallIds"]
                or e.get("contributesWallMaterial") is not False
                or len(hosts) != 2 or len(set(hosts)) != 2 or hosts != door["placementHostWallIds"]
                or any(k not in index for k in hosts for index in (walls, barriers, stock, decisions))):
            return False
        swings = door.get("swingObservations", [])
        arcs = [s.get("arcSourceId") for s in swings]
        if (len(arcs) not in (1, 2) or len(set(arcs)) != len(arcs)
                or any(a not in door["sourceIds"] or ink.get(a, {}).get("shape", {}).get("kind") != "arc"
                       for a in arcs)):
            return False
        layer = ink[arcs[0]].get("layer")
        if not layer or any(ink[a].get("layer") != layer for a in arcs):
            return False
        tips = endpoints(nodes, e)
        length = dist(*tips)
        observed = dist(*pair(door))
        if (tips != pair(door["placementThreshold"]) or length <= EPS
                or not observed*.999 <= length <= observed*1.16):
            return False
        caps, insets = [], []
        for i, (name, jamb, frame) in enumerate(zip(hosts, tips, pair(door), strict=True)):
            body, wall, decision, boundary = stock[name], walls[name], decisions[name], barriers[name]
            sources = body["sourceIds"]
            neighbors = incident[e[ENDS[i]]]
            if (len(neighbors) != 2 or not any(t["wallIds"] == [name] and not t["openingIds"]
                    and t.get("contributesWallMaterial") is True for t in neighbors)
                    or decision != wall["decision"] or decision["status"] != "Ready"
                    or decision.get("reason") != "source_bounded_grouped_frame"
                    or decision.get("openingIds") != [key] or decision.get("wallId") != name
                    or body.get("body") != "FilledBody" or wall.get("body") != "FilledBody"
                    or body.get("curve") or wall.get("curve") or wall["openingIntervals"]
                    or boundary["requiresReview"] or len(boundary["spans"]) != 1
                    or pair(body) != pair(wall["centerLine"]) or pair(body) != pair(boundary["spans"][0])
                    or boundary["thickness"] != body["thickness"] or body["thickness"] <= EPS
                    or not sources or len(set(sources)) != len(sources)
                    or sources != decision.get("supportSourceIds") or sources != boundary.get("sourceIds")
                    or sources != wall.get("sourceIds")
                    or any(ink.get(k, {}).get("layer") != layer for k in sources)):
                return False
            a, b = pair(body)
            axis = _unit(jamb, tips[1-i])
            if (a != jamb or _dot(axis, subtract(b, a)) >= -EPS
                    or abs(cross(axis, subtract(b, a))) > EPS):
                return False
            # The wall polygon must be wholly inside visible source paint.
            # The cap may be wider where only the insulated core is ready.
            paint, intervals = [], []
            for k in sources:
                q = ink[k]["shape"]
                if q["kind"] == "polyline" and k in visible and q.get("closed") and q.get("filled"):
                    paint.append((k, polygon(q["points"])))
                if q["kind"] == "line" and k in door["sourceIds"]:
                    local = [subtract(p, a) for p in pair(q)]
                    if max(abs(_dot(axis, p)) for p in local) <= EPS:
                        intervals.append(sorted(cross(axis, p) for p in local))
            if not intervals or not paint:
                return False
            cover = coverage(bar(a, b, body["thickness"]), paint)
            lo, hi = min(u for u, v in intervals), max(v for u, v in intervals)
            width = hi-lo
            tol = width*1e-5
            delta = subtract(frame, jamb)
            if (cover["regionArea"]-cover["unionArea"] > EPS
                    or not .04*observed <= width < .25*observed
                    or abs(lo+hi) > 2*tol or interval_union(intervals) < width-tol
                    or not .7*width <= body["thickness"] <= width+tol
                    or abs(cross(axis, delta)) > .05*width):
                return False
            caps.append(width)
            insets.append(_dot(axis, delta))
        return (abs(caps[0]-caps[1]) <= min(caps)*1e-5
                and abs(insets[0]-insets[1]) <= .02*min(caps))

    result = {}
    for link in links:
        if len(link["openingIds"]) == 1 and names[link["connectionId"]] == 1:
            key = link["openingIds"][0]
            if key in doors and key not in already and uses[key] == 1 and proved(link, doors[key], key):
                result[key] = link
    return result


def pocket_links(page, raw):
    """An empty sliding chase has two separate rails, a back and four logical contacts."""
    edges = page["wallGraph"]["edges"]
    contacts = [e for e in edges if e.get("connectionKind") == "PocketJambContact"]
    if not contacts or raw is None:
        return {}
    nodes = keyed(page["wallGraph"]["nodes"], "id")
    doors = keyed(page["openings"], "id")
    original = keyed(raw["openings"], "id")
    walls = keyed(page["walls"], "wallId")
    barriers = keyed(page["barriers"], "wallId")
    stock = keyed(raw["walls"], "id")
    decisions = keyed(raw["placementDecisions"], "wallId")
    ink = keyed(raw["primitives"], "id")
    external = page["exteriorConnections"]["edges"]
    names = Counter(e.get("connectionId") for e in edges)
    names.update(e["id"] for e in external)
    uses = Counter(k for e in edges + external for k in e["openingIds"])
    solids, _ = placed_material(page)
    incident, arms = defaultdict(list), defaultdict(list)
    for edge in edges:
        for field in ENDS:
            incident[edge[field]].append(edge)
    for edge in contacts:
        if edge.get("materialWallIds"):
            arms[edge["materialWallIds"][0]].append(edge)

    def valid_body(k):
        if any(k not in data for data in (walls, stock, decisions, barriers)):
            return False
        row, wall, choice, body = stock[k], walls[k], decisions[k], barriers[k]
        sources = row["sourceIds"]
        return (choice == wall["decision"] and choice["status"] == "Ready"
                and not row.get("curve") and not wall.get("curve") and not wall["openingIntervals"]
                and not body["requiresReview"] and len(body["spans"]) == 1
                and pair(row) == pair(wall["centerLine"]) == pair(body["spans"][0])
                and body["thickness"] == row["thickness"] > EPS and dist(*pair(row)) > EPS
                and sources and sources == body["sourceIds"] == wall["sourceIds"]
                and len(set(sources)) == len(sources) and not set(sources)-ink.keys()
                and not set(sources)-set(choice["supportSourceIds"]))

    def attached(node, owner, location, count):
        links = incident[node]
        return (point(nodes[node]["position"]) == location and len(links) == count
                and sum(e["wallIds"] == [owner] and not e["openingIds"]
                        and e.get("contributesWallMaterial") is True for e in links) == 1)

    def proved(portal, key):
        door = doors[key]
        hosts = door.get("placementHostWallIds", [])
        glazed = door.get("evidence") == "SignedGlazedPocketDoor"
        if (door.get("kind") != "Door" or door.get("operation") != "Sliding"
                or not glazed and door.get("evidence") != "AuthoredPocketSlidingDoor"
                or key not in original or any(door.get(f) != v for f, v in original[key].items())
                or not door.get("placementThreshold") or not door.get("sourceIds")
                or portal.get("sourceIds") != door["sourceIds"] or set(door["sourceIds"])-ink.keys()
                or len(hosts) != 3 or len(set(hosts)) != 3 or portal.get("materialWallIds") != hosts
                or any(not valid_body(k) for k in hosts)
                or any(decisions[k].get("openingIds") != [key] for k in hosts[1:])
                or decisions[hosts[0]].get("openingIds") not in ([], [key])):
            return
        stop, *rails = hosts
        start, mouth = endpoints(nodes, portal)
        span = dist(start, mouth)
        width = stock[stop]["thickness"]
        tol = width*1e-4  # Only for drawing quantization, never graph incidence.
        if ((start, mouth) != pair(door["placementThreshold"]) or span <= width
                or max(map(dist, (start, mouth), pair(door))) > tol
                or not attached(portal["startNodeId"], stop, start, 2)
                or len(incident[portal["endNodeId"]]) != 3 or start not in pair(stock[stop])):
            return
        axis = _unit(start, mouth)

        def frame(p):
            delta = subtract(p, mouth)
            return _dot(axis, delta), cross(axis, delta)

        links, rear = [portal], None
        for rail in rails:
            if len(arms[rail]) != 2:
                return
            front, back = sorted(arms[rail], key=lambda e: len(e["materialWallIds"]))
            if (front["materialWallIds"] != [rail] or len(back["materialWallIds"]) != 2
                    or front["startNodeId"] != portal["endNodeId"]
                    or not all(attached(e["endNodeId"], rail, p, 2) for e, p in
                               zip((front, back), pair(stock[rail])))
                    or front.get("sourceIds") != stock[rail]["sourceIds"]):
                return
            other = back["materialWallIds"][1]
            if (other in hosts or not valid_body(other) or back.get("sourceIds") != stock[other]["sourceIds"]
                    or rear and rear != (other, back["startNodeId"])):
                return
            rear = other, back["startNodeId"]
            links.extend((front, back))
        tail, rear_node = rear
        if any(not e.get("connectionId") or names[e["connectionId"]] != 1 or e["wallIds"]
               or e["openingIds"] != ([key] if e is portal else [])
               or e.get("contributesWallMaterial") is not False for e in links):
            return
        seat, far = sorted(pair(stock[tail]), key=frame)
        depth, shift = frame(seat)
        finish, drift = frame(far)
        begin, offset = min(map(frame, pair(stock[stop])))
        if (not attached(rear_node, tail, seat, 3) or not EPS < depth < finish or begin >= -span
                or max(abs(shift), abs(drift), abs(offset), abs(stock[tail]["thickness"]-width)) > tol):
            return
        half = width*.5
        skin = stock[rails[0]]["thickness"]
        rails.sort(key=lambda k: frame(pair(stock[k])[0])[1])
        reason = "source_bounded_sliding_frame"
        for side, rail in zip((-1, 1), rails):
            a, b = map(frame, pair(stock[rail]))
            center = side*(half-skin*.5)
            if (not EPS < skin < half or decisions[rail].get("reason") != reason
                    or decisions[rail].get("supportWallIds") != ([stop] if glazed else [stop, tail])
                    or max(abs(stock[rail]["thickness"]-skin), dist(a, (0., center)),
                           dist(b, (depth, center))) > tol):
                return

        # Reconstruct the profile from native line pairs or from the entire
        # concave paint boundary. Simple bounding boxes would fill the chase.
        def strokes(k):
            return [sorted(map(frame, pair(ink[i]["shape"]))) for i in stock[k]["sourceIds"]
                    if ink[i]["shape"]["kind"] == "line"]

        def contour(k, points):
            paints = [ink[i]["shape"] for i in stock[k]["sourceIds"] if ink[i]["shape"].get("filled")]
            if len(paints) != 1 or not paints[0].get("closed"):
                return False
            shape = list(map(frame, map(point, paints[0]["points"])))
            if shape and shape[0] == shape[-1]:
                shape.pop()
            return len(shape) == len(points) and any(
                max(map(dist, points, seq[i:]+seq[:i])) <= tol
                for seq in (shape, shape[::-1]) for i in range(len(shape)))

        inner = half-skin
        others = [(k, poly) for k, poly in solids if k not in hosts and k != tail]
        if (coverage(bar(start, mouth, width), others)["unionArea"] > EPS
                or coverage(bar(mouth, seat, 2*inner), others)["unionArea"] > EPS):
            return
        if glazed:
            for k, lo, hi, faces in [(stop, begin, -span, (-half, half)),
                                      (rails[0], 0., depth, (-half, -inner)),
                                      (rails[1], 0., depth, (inner, half))]:
                if not all(any(a[0] <= lo+tol and b[0] >= hi-tol
                               and max(abs(a[1]-face), abs(b[1]-face)) <= tol for a, b in strokes(k))
                           for face in faces):
                    return
            for x, h in ((depth, inner), (finish, half)):
                if not any(max(map(dist, sorted(line, key=lambda p: p[1]), [(x, -h), (x, h)])) <= tol
                           for line in strokes(tail)):
                    return
            if not any(ink[i]["shape"]["kind"] == "text" for i in door["sourceIds"]):
                return
        else:
            shared = set.intersection(*(set(stock[k]["sourceIds"]) for k in (*rails, tail)))
            # A short heel partly hidden by a perpendicular finish is placed
            # to three quarters of the painted depth only with a cut receipt.
            receipts = [v for v in raw.get("shortPocketCuts", ()) if v["stockSourceId"] in shared]
            if len(receipts) > 1:
                return
            if receipts and receipts[0].get("insetHeel"):
                cut = receipts[0]
                chase = [frame(point(p)) for p in cut["chase"]]
                rough = [frame(point(p))[0] for p in cut["rough"]]
                if (not cut.get("visibleRails") or len(chase) != 4 or len(rough) != 4
                        or max(map(dist, sorted(chase, key=lambda p: (round(p[0]/tol), p[1]))[-2:],
                                   [(depth, -inner), (depth, inner)])) > tol
                        or max(abs(min(rough)+span), abs(max(rough))) > tol):
                    return
                finish += (finish-depth)/3
            if (not any(ink[k]["shape"].get("filled") and k in door["sourceIds"] for k in shared)
                    or not contour(stop, [(begin, -half), (-span, -half), (-span, half), (begin, half)])
                    or not contour(tail, [(0, -half), (finish, -half), (finish, half), (0, half),
                                          (0, inner), (depth, inner), (depth, -inner), (0, -inner)])):
                return
        return links

    result = {}
    for e in edges:
        if e.get("connectionKind") == "DoorThreshold" and len(e["openingIds"]) == 1:
            key = e["openingIds"][0]
            if key in doors and uses[key] == 1 and (links := proved(e, key)):
                result[key] = links
    return result


def _frame_geometry(record, observations, ink, *, grouped=False):
    """Check the aperture against the original PDF strokes in its own coordinate system."""
    o, depth = record["opening"], record["depth"]
    a,b = pair(o)
    length = dist(a,b)
    if (length <= EPS or depth <= EPS or not isfinite(depth) or not o.get("requiresReview")
            or not observations or (not grouped and o["id"] != observations[0]["id"])
            or grouped and (o["kind"] != "Window" or len(set(q["id"] for q in observations)) != len(observations)
                            or any(q["id"] == o["id"] for q in observations))
            or any(q.get("kind")!=o["kind"] or q.get("physicalJambs") for q in observations)):
        return False
    ids = set(o["sourceIds"])
    source = {i for q in observations for i in q["sourceIds"]}
    if not source <= ids <= ink.keys() or len(ids)!=len(o["sourceIds"]):
        return False
    axis = _unit(a,b)
    eps = length * 1e-5
    def project(p):
        d = subtract(p,a)
        return _dot(d,axis),cross(axis,d)
    # Keep the numerical test for attachment to graph nodes separately at
    # full precision. Small source-rounding here applies to ink alone.
    rails, caps = [], []
    for i in ids:
        f = ink[i]["shape"]
        if f["kind"] == "line":
            parts = [pair(f)]
        elif f["kind"] == "polyline" and f.get("closed") and f.get("filled"):
            vertices = list(map(point,f["points"]))
            parts = _segments(vertices)
        else:
            continue
        for start,end in parts:
            (x,y),(u,v) = project(start),project(end)
            if abs(x-u)<=eps:
                caps.append((x,min(y,v),max(y,v)))
            if abs(y-v)<=eps:
                rails.append((y,min(x,u),max(x,u)))
    def covers(strokes, at, lo, hi):
        parts = [(max(lo,x),min(hi,y)) for z,x,y in strokes
                 if abs(z-at)<=eps and min(y,hi)>max(x,lo)]
        return hi-lo>eps and interval_union(parts)>=hi-lo-eps
    half = depth/2
    ends = [covers(caps,x,-half,half) for x in (0,length)]
    if o["kind"]=="Window":
        if len(observations)==1:
            pane = observations[0]
            (u,y),(v,z) = map(project,pair(pane))
            return (o["evidence"]=="CompositeWindowFrame" and pane["evidence"]=="FiniteWindowAssembly"
                    and not o.get("swingObservations") and all(ends) and 0<u<v<length
                    and max(abs(y),abs(z),abs(u+v-length))<=eps
                    and all(covers(rails,t,0,length) for t in (-half,half))
                    and not any(eps<x<length-eps and covers(caps,x,-half,half) for x,_,_ in caps))
        if (len(observations) not in (2,4) or o["evidence"]!="CompositeWindowFrame"
                or any(q["evidence"]!="FiniteWindowAssembly" for q in observations)
                or o.get("swingObservations") or not any(ends)
                or not all(any(abs(z-at)<=eps and abs(x)<=eps and abs(y-length)<=eps
                               for z,x,y in rails) for at in (-half,half))):
            return False
        if not all(ends):
            # An inset pair must have two continuous sills and matching returns.
            if not any(0<x<length/2 and y-z>depth*.22 and -half<z<y<half
                       and covers(caps,length-x,z,y) and covers(rails,z,0,length)
                       and covers(rails,y,0,length) for x,z,y in caps):
                return False
        for first,second in zip(observations[::2],observations[1::2]):
            pts = [project(p) for q in (first,second) for p in pair(q)]
            u,v,w,z = sorted(p[0] for p in pts)
            if (first.get("hostWallIds")!=second.get("hostWallIds")
                    or not 0<u<v<w<z<length or w-v>length*.16
                    or max(abs(y) for x,y in pts)>=half
                    or max(y for x,y in pts)-min(y for x,y in pts)>eps
                    or abs(dist(*pair(first))+dist(*pair(second))-(v-u+z-w))>eps
                    or not any(-half<y<half and abs(x-v)<=eps and covers(rails,y,v,w)
                               for y,x,_ in rails)
                    or any(v-eps<=x<=w+eps and covers(caps,x,-half,half) for x,_,_ in caps)):
                return False
        return True
    # Tapered fills lose a small fraction of their thickness on one face.
    # Do not apply that allowance to the length or the opposite face.
    for i,x in enumerate((0,length)):
        if not ends[i]:
            ends[i] = (covers(caps,x,-half,half-depth*.00025)
                       or covers(caps,x,-half+depth*.00025,half))
    if (not all(ends) or len(observations)>2 or o.get("operation")!="Hinged"
            or o["evidence"]!="WallGapSwing" or not o.get("swingObservations")):
        return False
    # If the hinge sits on a finish outside the structural core, both
    # independently drawn core faces must run away from each terminal.
    outflow = all(any(abs(z-at)<=eps and (abs(y)<=eps and x< -eps if i==0 else
                     abs(x-length)<=eps and y>length+eps) for z,x,y in rails)
                  for at in (-half,half) for i in (0,1))
    original = [s for q in observations for s in q["swingObservations"]]
    if original==o["swingObservations"]:
        if len(observations)!=1 or observations[0]!=o:
            return False
    else:
        if (any(q["evidence"]!="FiniteJambSwing" for q in observations)
                or any(s["openLeafSourceIds"] or not s["closedLeafSourceIds"] for s in original)
                or [dict(s,openTip=s["closedTip"],closedTip=s["openTip"],
                         openLeafSourceIds=s["closedLeafSourceIds"],closedLeafSourceIds=[])
                    for s in original]!=o["swingObservations"]):
            return False
    for s in o["swingObservations"]:
        arc = ink[s["arcSourceId"]]["shape"]
        h,op,cl = [point(s[k]) for k in ("hinge","openTip","closedTip")]
        if (arc["kind"]!="arc" or point(arc["center"])!=h or s["arcSourceId"] not in ids
                or not s["openLeafSourceIds"] or set(s["openLeafSourceIds"])-ids
                or any(ink[i]["shape"]["kind"]!="line" for i in s["openLeafSourceIds"])):
            return False
        tips = [(h[0]+arc["radius"]*cos(u),h[1]+arc["radius"]*sin(u))
                for u in (arc["startAngle"],arc["startAngle"]+arc["sweep"])]
        if (not any(max(dist(op,t),dist(cl,v))<=EPS for t,v in (tips,tips[::-1]))
                or abs(_dot(_unit(h,op),axis))>.003 or abs(cross(_unit(h,cl),axis))>.003
                or min(dist(h,a),dist(h,b))>depth
                or abs(project(h)[1])>half+arc["radius"]*(.03 if outflow else .003)
                or not 0<project(cl)[0]<length):
            return False
    return (o["hinge"]==original[0]["hinge"] and (len(observations)==1 or
            dist(*[point(q["swingObservations"][0]["openTip"]) for q in observations])<eps*6))


def _recessed_terminals(row, depth, walls, barriers, ink):
    """Check the cut at the core faces and its complete transverse cap in the source."""
    axis = _unit(*pair(row))
    layer = ink[row["sourceIds"][0]].get("layer")
    eps = depth*1e-6
    if layer is None:
        return False
    ends = pair(row["placementThreshold"])
    if abs(cross(axis,subtract(*ends)))>eps:
        return False
    hosts = row["placementHostWallIds"]
    if abs(barriers[hosts[0]]["thickness"]-barriers[hosts[1]]["thickness"])>eps:
        return False
    for i,(owner,tip,p) in enumerate(zip(hosts,ends,pair(row))):
        half = barriers[owner]["thickness"]/2
        shift = subtract(tip,p)
        if (walls[owner].get("body")!="ParallelFaces" or half<=eps or abs(_dot(axis,shift))>eps
                or abs(cross(axis,shift))+half>=depth/2-eps*.5):
            return False
        def strokes(ids):
            for k in ids:
                t=ink.get(k,{})
                if t.get("layer")==layer and t["shape"]["kind"]=="line":
                    yield tuple((_dot(axis,subtract(q,tip)),cross(axis,subtract(q,tip)))
                                for q in pair(t["shape"]))
        caps = [(min(y,v),max(y,v)) for (x,y),(u,v) in strokes(row["sourceIds"])
                if max(abs(x),abs(u))<=eps and min(y,v)>=-half-eps and max(y,v)<=half+eps]
        if interval_union(caps)<2*half-eps:
            return False
        for side in (-half,half):
            if not any(abs(x)<=eps and abs(y-side)<=eps and abs(y-v)<=eps
                       and (u-x)*(1 if i else -1)>eps
                       for seg in strokes(walls[owner]["sourceIds"])
                       for ((x,y),(u,v)) in (seg,seg[::-1])):
                return False
    return True


def _prior_frame(row, ids, previous, original):
    if not previous:
        return True
    prior=previous.get(ids[0],{})
    if "frameAxisSourceOpeningIds" not in prior:
        return all(i in previous and not previous[i].get("placementHostWallIds") and
                   all(previous[i].get(k)==v for k,v in original[i].items()) for i in ids)
    # Old releases may already have grouped these observations. Only adding
    # a first placement link is allowed. A pre-existing threshold is frozen.
    if prior.get("placementHostWallIds") or "placementThreshold" in prior:
        return prior==row
    keep=lambda r:{k:v for k,v in r.items() if k not in ("placementHostWallIds","placementThreshold")}
    return keep(prior)==keep(row) and not set(ids[1:]).intersection(previous)


def frame_axis_links(page, raw, previous=None):
    """Independently audit grouped observations and exact edge-to-solid incidence."""
    rows = keyed(page["openings"],"id")
    changed = {k for k,v in rows.items() if "frameAxisSourceOpeningIds" in v}
    records = raw.get("frameAxis",[]) if raw else []
    if not changed and not records:
        return {},[]
    if not raw:
        return {},["missing frame evidence"]
    ink = keyed(raw["primitives"],"id")
    original = keyed(raw["openings"],"id")
    for proof in records:
        if proof["opening"]["id"] not in changed:
            # A derived frame may be withheld when final material occupies
            # the lane. In that event every observation must remain intact.
            if any(k not in rows or k not in original or
                   any(rows[k].get(f)!=v for f,v in original[k].items())
                   for k in proof["originalOpeningIds"]):
                return {},["missing corrected frame or original observation"]
    barriers = keyed(page["barriers"],"wallId")
    walls = keyed(page["walls"],"wallId")
    edges = page["wallGraph"]["edges"]
    nodes = keyed(page["wallGraph"]["nodes"],"id")
    solids,_ = placed_material(page)
    used, links, errors = set(),{},[]
    for key in sorted(changed):
        row = rows[key]
        ids = row["frameAxisSourceOpeningIds"]
        matches = [q for q in records if q["opening"]["id"]==key]
        if (len(matches)!=1 or not ids or ids[0]!=key or len(set(ids))!=len(ids)
                or used.intersection(ids) or set(ids)-original.keys()
                or set(ids[1:]).intersection(rows) or matches[0]["originalOpeningIds"]!=ids
                or not _prior_frame(row,ids,previous,original)
                or any(row.get(k)!=v for k,v in matches[0]["opening"].items())
                or not _frame_geometry(matches[0],[original[i] for i in ids],ink)):
            errors.append(f"{key} unsupported frame geometry")
            continue
        used.update(ids)
        thickness = matches[0]["depth"]
        lane = bar(*pair(row),thickness)
        if coverage(lane,solids)["unionArea"]>EPS:
            errors.append(f"{key} material in measured frame")
            continue
        hosts = row["placementHostWallIds"]
        portal = [e for e in edges if set(e["openingIds"]).intersection(ids)]
        if not hosts:
            if portal or row.get("placementThreshold"):
                errors.append(f"{key} unhosted frame has threshold")
            continue
        recessed = row["kind"]=="Window" and len(ids)==2
        if (row["kind"] not in {"Door","Window"} or (row["kind"]=="Window" and len(ids)>2)
                or len(portal)!=1 or not row.get("placementThreshold")
                or len(set(hosts))!=2 or len(hosts)!=2 or set(hosts)-barriers.keys()
                or (recessed and not _recessed_terminals(row,thickness,walls,barriers,ink))
                or any(set(ids).intersection(e["openingIds"]) for e in page["exteriorConnections"]["edges"])):
            errors.append(f"{key} invalid frame hosts")
            continue
        e = portal[0]
        if (e["openingIds"]!=[key] or e["wallIds"] or e.get("materialWallIds")!=hosts
                or e.get("contributesWallMaterial") is not False or e.get("connectionKind")!=row["kind"]+"Threshold"
                or e.get("connectionId")!="frame-axis:"+key or endpoints(nodes,e)!=pair(row["placementThreshold"])):
            errors.append(f"{key} invalid frame portal")
            continue
        axis = _unit(*pair(row))
        for i,(owner,tip,p) in enumerate(zip(hosts,endpoints(nodes,e),pair(row))):
            body = barriers[owner]
            delta = subtract(tip,p)
            loss = thickness-body["thickness"]
            if (abs(_dot(delta,axis))>EPS
                    or (not recessed and (loss < -EPS or loss>thickness*.00025
                    or abs(abs(cross(delta,axis))*2-loss)>EPS
                    or not set(walls[owner]["sourceIds"]).intersection(row["sourceIds"])))
                    or not any(tip in pair(s) and not s.get("curve") for s in body["spans"])
                    or not any(e[ENDS[i]] in (t["startNodeId"],t["endNodeId"]) and t["wallIds"]==[owner]
                               and not t["openingIds"] and t["contributesWallMaterial"] for t in edges)):
                errors.append(f"{key} unsupported frame terminal")
                break
        else:
            links[key]=e
    return links, errors


def _splayed_return(links, nodes, walls, incidence, degree):
    if len(links)!=2:
        return False
    first,last=links
    if (first["endNodeId"]!=last["startNodeId"] or first["sourceIds"]!=last["sourceIds"]
            or len(first["materialWallIds"])!=2 or first["materialWallIds"]!=last["materialWallIds"]
            or any(w not in walls for w in first["materialWallIds"])):
        return False
    start,corner,end=first["startNodeId"],first["endNodeId"],last["endNodeId"]
    anchor,arm=first["materialWallIds"]
    source=first["sourceIds"]
    if (any(degree[x]!=2 for x in [start,corner,end]) or incidence[corner]
            or anchor not in incidence[start] or arm not in incidence[end]
            or walls[arm]["decision"].get("supportSourceIds")!=source
            or any(walls[w]["body"]!="ParallelFaces" or len(walls[w]["sourceIds"])!=2
                   or not set(walls[w]["sourceIds"])<=set(source) for w in (anchor,arm))):
        return False
    a,b=pair(walls[anchor]["centerLine"])
    c,d=pair(walls[arm]["centerLine"])
    u,v=_unit(a,b),_unit(c,d)
    t=walls[anchor]["thickness"]
    gap=subtract(c,a)
    back=-_dot(gap,u)
    elbow=(a[0]-u[0]*back,a[1]-u[1]*back)
    return (abs(_dot(u,v))<=1e-7 and min(map(abs,(*u,*v)))>.05
            and .44*t<=back<.84*t and .45*t<=_dot(gap,v)<.58*t
            and point(nodes[start]["position"])==a and point(nodes[end]["position"])==c
            and dist(point(nodes[corner]["position"]),elbow)<=EPS)


def _section_intersects(segment, center, u, v, du, dv):
    """Clip a source segment against the candidate rectangle in local coordinates."""
    a, b = segment
    lo, hi = 0., 1.
    for axis, half in ((u, du), (v, dv)):
        x = _dot(subtract(a, center), axis)
        dx = _dot(subtract(b, a), axis)
        if abs(dx) < 1e-12:
            if abs(x) > half:
                return False
        else:
            first, last = sorted(((-half-x)/dx, (half-x)/dx))
            lo, hi = max(lo, first), min(hi, last)
            if lo > hi:
                return False
    return True


def _section_masks(ink):
    for key, row in ink.items():
        shape = row["shape"]
        if shape["kind"] == "polyline" and shape.get("filled") and shape["points"]:
            xs, ys = zip(*map(point, shape["points"]))
            yield key, min(xs), min(ys), max(xs), max(ys)
        elif shape["kind"] == "image":
            yield key, *point(shape["min"]), *point(shape["max"])


_SECTION_PROOFS = {
    "measured-section:": ("source_bounded_wall_section", None),
    "sparse-body:": ("sparse_wall_section", "FilledBody"),
    "overprinted-core:": ("overprinted_core", "FilledBody"),
    "verified-body:": ("verified_wall_section", "FilledBody"),
    "outlined-raster:": ("outlined_raster_section", "ParallelFaces"),
    "compound-body:": ("compound_wall_section", "ParallelFaces"),
}


def _section_link(links, nodes, walls, incidence, degree, ink, raw, masks):
    """Verify an actual body-to-face contact or two returns on the same closed path."""
    first = links[0]
    owners, sources = first["materialWallIds"], first["sourceIds"]
    cid = first["connectionId"]
    corner = ":section-corner:" in cid
    if (len(links) != (2 if corner else 1)
            or not re.fullmatch(rf"p{raw['pageNumber']}:section-(through|corner):[1-9]\d*", cid)
            or len(owners) != 2 or len(set(owners)) != 2 or set(owners)-walls.keys()
            or not sources or set(sources)-ink.keys()
            or any(e["wallIds"] or e["openingIds"] or e["contributesWallMaterial"] is not False
                   or e["materialWallIds"] != owners or e["sourceIds"] != sources
                   or e["endNodeId"] != first["endNodeId"] for e in links)):
        return False
    a, b = (walls[k] for k in owners)
    legacy = all(k.startswith("measured-section:") for k in owners)
    for k,w in zip(owners,(a,b)):
        reason, body = _SECTION_PROOFS.get(k.partition(":")[0]+":", (None,None))
        d = w["decision"]
        if k.startswith("verified-body:") and w["body"] == "ParallelFaces":
            ids = w["sourceIds"]
            if len(ids) != 2 or ids[0] == ids[1]:
                return False
            pens = [ink[s].get("strokeWidth") or 0. for s in ids]
            if not (isfinite(pens[0]) and pens[0] > 0. and pens[0] == pens[1]):
                return False
            body = "ParallelFaces"
        if (not reason or d["status"] != "Ready" or d["reason"] != reason
                or (body and w["body"] != body)
                or (k.startswith("compound-body:") and len(set(w["sourceIds"])) < 2)
                or (corner and not legacy and len(w["sourceIds"]) != 1)
                or w.get("curve") or w["thickness"] <= 0 or w.get("openingIntervals")
                or d.get("openingIds") or d.get("placementExtent")):
            return False
    precision = EPS if legacy else 64. * 2.**-52 * max(
        1., *(abs(z) for w in (a,b) for q in pair(w["centerLine"]) for z in q))
    hub = first["endNodeId"]
    h = point(nodes[hub]["position"])
    wa, wb = a["thickness"]/2, b["thickness"]/2
    dirs = []
    for i, edge in enumerate(links):
        tip = edge["startNodeId"]
        p = point(nodes[tip]["position"])
        near, far = sorted(pair(walls[owners[i]]["centerLine"]), key=lambda q:dist(p,q))
        axis = _unit(far,near)
        tolerance = precision
        if legacy and not corner and all(k.startswith("pdf:") and ":path:" in k for k in sources):
            tolerance = max(EPS,min(2.**-22*max(map(abs,h)),2.5e-5*min(wa,wb)))
        if (degree[tip] != 2 or incidence[tip] != {owners[i]} or dist(p,near)>precision
                or abs(cross(axis,subtract(h,p)))>EPS
                or dist(_scaled(p,axis,(wb,wa)[i]),h)>tolerance):
            return False
        dirs.append(axis)
    u = dirs[0]
    v = dirs[1] if corner else _unit(*pair(b["centerLine"]))
    if abs(_dot(u,v))>EPS:
        return False
    depth = wb if corner else dist(h,p)/2
    center = h if corner else _scaled(h,u,-depth)
    if any(_section_intersects(pair(o),center,u,v,depth+EPS,wa+EPS)
           for o in raw.get("openings",())):
        return False
    if not corner:
        ends = pair(b["centerLine"])
        return (degree[hub] == 3 and incidence[hub] == {owners[1]}
                and sources == sorted(set(a["sourceIds"] + b["sourceIds"]))
                and subsegment((_scaled(h,v,-wa),_scaled(h,v,wa)),ends))
    if (degree[hub] != 2 or incidence[hub] or len(sources) != 1
            or set(sources) != set(a["sourceIds"]) & set(b["sourceIds"])):
        return False
    dx, dy = (abs(x)*wb + abs(y)*wa for x,y in zip(u,v))
    if any(key != sources[0] and x1 > h[0]-dx+EPS and x0 < h[0]+dx-EPS
           and y1 > h[1]-dy+EPS and y0 < h[1]+dy-EPS
           for key,x0,y0,x1,y1 in masks):
        return False
    shape = ink[sources[0]]["shape"]
    if (shape["kind"] != "polyline" or not 4 <= len(shape["points"]) <= 4096
            or any(w["body"] != ("FilledBody" if shape.get("filled") else "ParallelFaces")
                   for w in (a,b))):
        return False
    poly = list(map(point,shape["points"]))
    if (not shape.get("closed") and poly[0] != poly[-1]
            or not all(inside(q,poly) for q in (h,_scaled(h,u,-1.1*wb),_scaled(h,v,-1.1*wa)))):
        return False
    outer = _scaled(_scaled(h,u,wb),v,wa)
    segments = [(p,q) for p,q in _segments(poly) if dist(p,q)>EPS]
    return (not any(_section_intersects(edge,h,u,v,wb-EPS,wa-EPS) for edge in segments)
            and all(any(subsegment((outer,z),edge) for edge in segments)
                    for z in (_scaled(outer,u,-2*wb),_scaled(outer,v,-2*wa))))


def _outlined_joint(arms,nodes,walls,incidence,degree,ink):
    """The four nested turns must pair at the same points, with distinct pens."""
    if len(arms)!=2:
        return False
    a,b=arms
    ids=a["sourceIds"]
    hosts=a["materialWallIds"]
    steps=[a["startNodeId"],a["endNodeId"],b["endNodeId"]]
    if (len(set(ids))!=8 or ids!=b["sourceIds"] or set(ids)-ink.keys()
            or len(hosts)!=2 or hosts!=b["materialWallIds"] or set(hosts)-walls.keys()
            or steps[1]!=b["startNodeId"] or any(degree[i]!=2 for i in steps) or incidence[steps[1]]
            or any(h not in incidence[i] for h,i in zip(hosts,steps[::2]))):
        return False
    x,p,y=[point(nodes[i]["position"]) for i in steps]
    dirs=[_unit(x,p),_unit(y,p)]
    if abs(_dot(*dirs))>EPS:
        return False
    slots={}
    pens={}
    for i,(h,start) in enumerate(zip(hosts,[x,y])):
        w=walls[h]
        d,n=dirs[i],dirs[1-i]
        half,along=w["thickness"]/2,walls[hosts[1-i]]["thickness"]/2
        if (w["decision"].get("reason")!="source_bounded_outline_stock" or abs(dist(start,p)-along)>EPS
                or start not in pair(w["centerLine"]) or abs(cross(_unit(*pair(w["centerLine"])),d))>EPS):
            return False
        for key in ids:
            t=ink[key]
            if t["shape"]["kind"]!="line":
                return False
            far,tip=sorted(pair(t["shape"]),key=lambda a:_dot(a,d))
            if abs(cross(_unit(far,tip),d))>EPS:
                continue
            u,v=[_dot(subtract(tip,p),z) for z in (d,n)]
            face=key in w["sourceIds"]
            if (_dot(subtract(far,p),d)>=-along or u*v<=0
                    or face and max(abs(abs(u)-along),abs(abs(v)-half))>EPS
                    or not face and (key not in w["decision"]["supportSourceIds"]
                        or not .3<=abs(u)/along<1 or not .3<=abs(v)/half<1)):
                return False
            pen=t.get("layer"),t.get("strokeWidth")
            if not all(pen) or pens.setdefault(face,pen)!=pen:
                return False
            slots[i,face,u>0]=tip
    return (len(slots)==8 and pens[True][0]!=pens[False][0] and pens[True][1]>=3*pens[False][1]
            and all(dist(slots[0,f,s],slots[1,f,s])<=EPS for f in (False,True) for s in (False,True)))



# A measured-frame link joins ready solids after the recorded exterior pass.
# Rebuild the evidence here. Matching a generated name alone proves nothing.
_FRAME_REASONS = {"source_bounded_stud_return": "stud-return:",
                  "source_bounded_framed_stock": ("framed-stock:", "frame-pier:", "frame-turn:"),
                  "source_bounded_composite_stock": "composite-stock:"}


def _frame_paths(primitive):
    shape = primitive["shape"]
    if shape["kind"] == "line":
        return [pair(shape)]
    if (shape["kind"] == "polyline" and not shape.get("filled") and not shape.get("closed")
            and 2 <= len(shape["points"]) <= 64):
        points = list(map(point, shape["points"]))
        return list(zip(points, points[1:]))
    return []


def _frame_layer(primitive):
    layer = (primitive.get("layer") or "").rstrip()
    label = re.search(r"(?:^|[\W_])(walls?|studs?|studwork|windows?)$", layer, re.I)
    if not label or primitive.get("layerCategoryOverride"):
        return None, None
    group = layer[:label.start(1)]
    if {"cabinet", "furniture", "fixture", "finish", "details", "detail", "legend",
        "doors", "windows", "titleblock"} & set(re.split(r"[\W_]", group.lower())):
        return None, None
    role = label[1].lower().rstrip("s")
    return group, "stud" if role == "studwork" else role


def _scaled(a, d, t):
    return a[0] + t*d[0], a[1] + t*d[1]


class _FrameAudit:
    """Use the native observations, the exported solids and the graph independently."""

    def __init__(self, page, raw):
        self.page = page
        self.raw = raw
        self.ink = keyed(raw["primitives"], "id")
        self.observed = keyed(raw["walls"], "id")
        self.decisions = keyed(raw["placementDecisions"], "wallId")
        self.walls = keyed(page["walls"], "wallId")
        self.barriers = keyed(page["barriers"], "wallId")
        self.nodes = keyed(page["wallGraph"]["nodes"], "id")
        self.original = keyed(raw["openings"], "id")
        self.rows = keyed(page["openings"], "id")
        self.solids = placed_material(page)[0]
        self.incident = defaultdict(list)
        self.portals = defaultdict(list)
        for edge in page["wallGraph"]["edges"]:
            for k in ENDS:
                self.incident[edge[k]].append(edge)
            for op in edge["openingIds"]:
                self.portals[op].append(edge)

    def tip(self, owner, node, *, jamb=False):
        w = self.walls[owner]
        d = self.decisions[owner]
        stock = self.observed[owner]
        body = self.barriers[owner]
        t = stock["thickness"]
        p = point(self.nodes[node]["position"])
        ends = pair(stock)
        if (d["status"] != "Ready" or w["decision"] != d or d.get("placementExtent")
                or (not jamb and (d["reason"] not in _FRAME_REASONS
                                  or not owner.startswith(_FRAME_REASONS[d["reason"]])))
                or (jamb and (d["reason"]!="paired_swing_returns" or not owner.startswith("swing-jamb:")))
                or w.get("curve") or stock.get("curve") or stock["body"] != "ParallelFaces"
                or w["body"] != stock["body"] or w["openingIntervals"]
                or body["requiresReview"] or t <= EPS or w["thickness"] != t or body["thickness"] != t
                or len(body["spans"]) != 1 or body["spans"][0].get("curve")
                or body["spans"] != w["spans"] or ends != pair(body["spans"][0])
                or ends != pair(w["centerLine"]) or p not in ends
                or body["sourceIds"] != stock["sourceIds"] or w["sourceIds"] != stock["sourceIds"]
                or not stock["sourceIds"] or set(stock["sourceIds"]+d["supportSourceIds"])-self.ink.keys()
                or self.nodes[node]["wallIds"] != [owner] or self.nodes[node]["degree"] != 2
                or len(self.incident[node]) != 2):
            return None
        physical = [e for e in self.incident[node] if e["contributesWallMaterial"] is True]
        if (len(physical) != 1 or physical[0]["wallIds"] != [owner] or physical[0]["openingIds"]
                or not subsegment(endpoints(self.nodes, physical[0]), ends)):
            return None
        return p, _unit(ends[1-ends.index(p)], p), t, owner

    def clear(self, region, own=None, *, cap=None, leader=()):
        if coverage(region, self.solids)["unionArea"] > EPS:
            return False
        others = [o for o in self.original.values() if o["id"] != own]
        others.extend(p["observation"] for p in self.raw.get("windowPanes", [])
                      if p["frameOpeningId"] != own)
        for o in others:
            hit = _polygon_clip(*pair(o), list(region), strict=True)
            if hit and (hit[1]-hit[0])*dist(*pair(o)) > EPS:
                return False
        if own is None:
            # A missing opening record must not let a connector run through
            # an independently drawn jamb or opaque mask in the source.
            (x,u),(y,v) = [(min(a),max(a)) for a in zip(*region)]
            for src in self.ink.values():
                if src["id"] in leader:
                    continue
                shape = src["shape"]
                portal = re.search(r"(?:^|[\W_])(doors?|windows?)$", src.get("layer") or "", re.I)
                if shape["kind"] == "image":
                    pts = [point(shape[k]) for k in ("min","max")]
                elif shape["kind"] == "line" and portal:
                    pts = pair(shape)
                elif shape["kind"] == "polyline" and (portal or shape.get("filled")):
                    pts = list(map(point,shape["points"]))
                else:
                    continue
                if pts and all(max(coords)>lo+EPS and min(coords)<hi-EPS
                               for coords,lo,hi in zip(zip(*pts),(x,y),(u,v))):
                    if (cap and shape.get("closed") and shape.get("filled")
                            and _frame_layer(src)==cap[1] and 9<=len(pts)<=25 and pts[0]==pts[-1]):
                        radii = [dist(pt,cap[0]) for pt in pts]
                        area = abs(signed_area(pts[:-1]))
                        if (0<max(radii)<=.1*cap[2] and min(radii)>=.96*max(radii)
                                and 2.8*max(radii)**2<=area<=3.2*max(radii)**2):
                            continue
                    return False
        return True

    def section(self, arm, side):
        """Find exactly two faces and two inset studs at the actual end of this wall."""
        tip, axis, width, owner = arm
        reach = (.5 if owner.startswith("frame-pier:") else 1.) * width
        rails = []
        groups = set()
        for key in self.observed[owner]["sourceIds"]:
            group, role = _frame_layer(self.ink[key])
            if not key.startswith("pdf:") or ":clip:" in key or role not in ("wall", "stud"):
                return None
            groups.add(group)
            segments = []
            for a, b in _frame_paths(self.ink[key]):
                if _dot(subtract(b, a), axis) < 0:
                    a,b = b,a
                station = _dot(subtract(b, tip), axis)
                if (dist(a, b) <= EPS or _dot(_unit(a,b), axis) <= .99998
                        or _dot(subtract(tip,a), axis) <= reach or station < -.01*width):
                    continue
                offset = _dot(subtract(_scaled(b, _unit(a,b), -station), tip), side)/width
                if abs(offset) < .54:
                    segments.append((offset, role, key, a, b))
            if len(segments) != 1:
                return None
            rails.extend(segments)
        rails.sort()
        if len(groups) != 1 or [r[1] for r in rails] != ["wall", "stud", "stud", "wall"]:
            return None
        a,b,c,d = [r[0] for r in rails]
        if (max(abs(a+.5), abs(d-.5)) > .025 or not .07 <= b-a < .23 or not .07 <= d-c < .23):
            return None
        return rails

    def _shoulders(self, arms, sections, extra, eps):
        # Each short opposing arm needs four continuations and two separate
        # transverse closures. Bare nearby strokes do not establish a shoulder.
        used = set()

        def unique(rail, condition):
            layer = _frame_layer(self.ink[rail[2]])
            found = [(key, b) for key in extra if key not in used and _frame_layer(self.ink[key]) == layer
                     for u,v in _frame_paths(self.ink[key]) for a,b in ((u,v),(v,u)) if condition(a,b)]
            if len(found) != 1:
                return None
            used.add(found[0][0])
            return found[0][1]

        for i, (_, d, t, _) in enumerate(arms):
            ends = []
            other = sections[1-i]
            for r in sections[i]:
                role = int(r[1] == "stud")
                if abs(_dot(subtract(r[-1], other[3-role][-1]), d)) > eps:
                    return False
                at = _scaled(r[-1], d, _dot(subtract(other[role][-1], r[-1]), d))
                end = unique(r, lambda a,b: dist(a,at) <= eps and _dot(_unit(a,b), d) > .999)
                if (not end or not .2 <= _dot(subtract(end, other[0][-1]), d)/t < 1.3
                        or ends and abs(_dot(subtract(end, ends[0]), d)) > eps):
                    return False
                ends.append(end)
            for j in (0,1):
                if not unique(sections[i][j], lambda a,b: max(dist(a,ends[j]),dist(b,ends[3-j])) <= eps):
                    return False
        return used == extra

    def _stepped(self, arms, sections, extra):
        """At a stepped junction require both turns and the real thinner
        continuation. Its backing contributes evidence, never a third arm."""
        indexes = [i for i,(p,d,t,k) in enumerate(arms) if k.startswith("frame-pier:")
                   and dist(*pair(self.observed[k]))<t]
        if len(indexes)!=1:
            return False
        i, = indexes
        p,x,t,key = arms[i]
        q,y,h,_ = arms[1-i]
        eps = .001*t
        proof = set(self.decisions[key]["supportSourceIds"])
        if abs(t-h)>eps or not any(o["evidence"]=="CappedBypassDoor" and any(
                {o["sourceIds"][j],o["sourceIds"][j+2]}<=proof for j in (0,1))
                for o in self.original.values()):
            return False
        used, body = set(),set()
        cap = None
        for j in (0,1):
            layer = _frame_layer(self.ink[sections[i][j][2]])
            def next_leg(tip,axis):
                leg, = [(sid,a,b) for sid in extra if _frame_layer(self.ink[sid])==layer
                         for l,r in _frame_paths(self.ink[sid]) for a,b in ((l,r),(r,l))
                         if dist(a,b)>eps and dist(a,tip)<eps and _dot(_unit(a,b),axis)>.999999]
                used.add(leg[0])
                return leg
            side = next_leg(sections[i][j][-1],y)
            across = next_leg(side[-1],x)
            back = next_leg(across[-1],(-y[0],-y[1]))
            outer = next_leg(back[-1],x)
            inner = next_leg(sections[1-i][j][-1],x)
            if (side[0] not in proof or any(not self.ink[k].get("strokeWidth")
                                          for k,_,_ in (side,across,back,inner))
                    or any(not .2*t<=dist(a,b)<.75*t for _,a,b in (side,back))
                    or min(dist(a,b) for _,a,b in (inner,outer))<=3*t
                    or _dot(subtract(inner[1],outer[1]),x)<=eps):
                return False
            body.update((outer[0],inner[0]))
            mid = _scaled(across[1],subtract(across[2],across[1]),.5)
            if j==0:
                width = _dot(subtract(outer[1],inner[1]),y)
                if (not .5*t<=width<.95*t or abs(dist(*across[1:])-width)>eps or not any(
                        o["evidence"]=="WallGapSwing" and o.get("swingObservations")
                        and across[0] in o["sourceIds"] and min(dist(z,mid) for z in pair(o))<eps
                        and _dot(_unit(mid,max(pair(o),key=lambda z:dist(z,mid))),y)>.9999
                        for o in self.original.values())):
                    return False
                cap,top,bottom,center = across[1],outer[1],inner[1],mid
            elif (abs(_dot(subtract(mid,center),y))>eps or abs(_dot(subtract(mid,center),x))>.01*width
                  or not all(.07*width<=v<.22*width for v in
                  (_dot(subtract(across[1],cap),x),_dot(subtract(top,outer[1]),y),
                   _dot(subtract(inner[1],bottom),y)))):
                return False
        at = _scaled(bottom,y,width*.5)
        return used==extra and sum(set(w["sourceIds"])==body and abs(w["thickness"]-width)<eps
                and any(dist(a,at)<eps and _dot(_unit(a,b),x)>.99999 for span in w["spans"]
                        for a,b in (pair(span),pair(span)[::-1])) for w in self.barriers.values())==1

    def _turn(self, arms, extra, opposite=None):
        (a,d,w,_), (b,n,h,_) = arms
        e = .02*min(w,h)
        hub = _scaled(a, d, _dot(subtract(b,a), d))
        if (abs(_dot(d,n)) > EPS or dist(hub, _scaled(a,d,h/2)) > e
                or dist(hub, _scaled(b,n,w/2)) > e):
            return None
        x = self.section(arms[0], (-n[0],-n[1]))
        y = self.section(arms[1], (-d[0],-d[1]))
        corner = _scaled(a,n,-w/2)
        if (not x or not y or _frame_layer(self.ink[x[0][2]]) != _frame_layer(self.ink[y[0][2]])
                or dist(x[2][-1], y[2][-1]) > e):
            return None
        backed = any(_dot(subtract(s[0][-1],p),u) >= .975*t
                     and _dot(subtract(s[1][-1],p),u) >= .76*t
                     for s,p,u,t in ((x,a,d,h), (y,b,n,w)))
        if dist(x[3][-1],y[3][-1])>e or any(dist(r[3][-1],corner)>e for r in (x,y)):
            # A crossing finish must terminate exactly on the opposite stud on BOTH sides.
            if not backed:
                return None
            for here,other,axis,t in ((x,y,d,h),(y,x,n,w)):
                extension=_dot(subtract(other[2][-1],corner),axis)
                if not .07*t<=extension<.23*t or dist(here[3][-1],_scaled(corner,axis,extension))>e:
                    return None
        if backed and extra:
            if (not all(_dot(subtract(s[0][-1],p),u)>=.975*t
                        and _dot(subtract(s[1][-1],p),u)>=.76*t
                        for s,p,u,t in ((x,a,d,h),(y,b,n,w)))
                    or not self._leader(extra,a,b,max(w,h),hub=hub)):
                return None
        elif not backed and not (self._shoulders(arms, [x,y], extra, e)
                                 or self._stepped(arms,[x,y],extra)):
            return None
        dx, dy = map(abs, subtract(a,b))
        lo,hi = [hub[0]-dx,hub[1]-dy],[hub[0]+dx,hub[1]+dy]
        box = [(lo[0],lo[1]),(hi[0],lo[1]),(hi[0],hi[1]),(lo[0],hi[1])]
        if opposite and not self.clear(box,leader=extra if backed else ()):
            # A tee need not have perfectly symmetric shoulders. Test the
            # actual interval between the opposed solid end planes.
            z,f,_,_ = opposite
            other, = [p for p,n,_,_ in arms if _dot(n,f)<-.999999]
            i = int(abs(f[1])>abs(f[0]))
            if (abs(cross(f,subtract(z,other)))>EPS
                    or dist(hub,_scaled(z,subtract(other,z),.5))>.02*min(w,h)):
                return None
            lo[i],hi[i] = sorted((z[i],other[i]))
            box = [(lo[0],lo[1]),(hi[0],lo[1]),(hi[0],hi[1]),(lo[0],hi[1])]
        return hub if self.clear(box,leader=extra if backed else ()) else None

    def _straight(self, arms, extra):
        (a,d,w,_), (b,n,h,_) = arms
        length = _dot(subtract(b,a),d)
        eps = min(w,h)*.018
        if (_dot(d,n) > -.999999 or abs(w-h) > eps or not .65 <= length/w < 1.55
                or abs(cross(d,subtract(b,a))) > eps or len(extra)>4):
            return None
        center = _scaled(a, subtract(b,a), .5)
        for side in ((-d[1], d[0]), (d[1], -d[0])):
            x, y = [self.section(arm,side) for arm in arms]
            if (not x or not y or any(x[i][2] != y[i][2] or x[i][3:] != y[i][3:][::-1]
                                      for i in (0,1))):
                continue
            used = set()
            for (p,axis,t,key), rails in zip(arms,[x,y]):
                if (dist(rails[-1][-1],_scaled(p,side,.5*t)) > eps or
                        not .06 <= _dot(subtract(rails[2][-1],p),axis)/length < .22):
                    return None
                for r in rails[2:]:
                    matches = [sid for sid in extra if sid in self.decisions[key]["supportSourceIds"]
                               and _frame_layer(self.ink[sid]) == _frame_layer(self.ink[r[2]])
                               for u,v in _frame_paths(self.ink[sid]) for i,j in ((u,v),(v,u))
                               if dist(i,r[-1]) < eps and _dot(subtract(j,i),side) >= .15*w
                               and _dot(_unit(i,j),side) > .998]
                    if not matches and sum(i==r[-1] and _dot(subtract(j,i),side)>=.5*w
                             and _dot(_unit(i,j),side)>.99998 for u,v in _frame_paths(self.ink[r[2]])
                             for i,j in ((u,v),(v,u)))==1:
                        continue
                    if len(matches) != 1:
                        return None
                    used.add(matches[0])
            region = bar(_scaled(center,d,-length/2),_scaled(center,d,length/2),w)
            if used == extra and self.clear(region):
                return center
        return None

    def joint(self, links):
        if len(links) not in (2,3):
            return False
        edge = links[0]
        kind = "SourceBackedPartitionT" if len(links) == 3 else "SourceBackedLiningContact"
        keys, ids = edge["materialWallIds"], edge["sourceIds"]
        mid = edge["endNodeId"]
        if (not re.fullmatch(rf"p{self.raw['pageNumber']}:framed-corner:[1-9]\d*", edge["connectionId"])
                or len(keys) != len(links) or keys != sorted(set(keys)) or ids != sorted(set(ids))
                or set(ids)-self.ink.keys() or self.nodes[mid]["wallIds"]
                or self.nodes[mid]["degree"] != len(links) or len(self.incident[mid]) != len(links)
                or any(e["endNodeId"] != mid or e["openingIds"] or e["wallIds"]
                       or e.get("contributesWallMaterial") is not False or e.get("addsWallMaterial")
                       or e.get("connectionKind") != kind or e["materialWallIds"] != keys
                       or e["sourceIds"] != ids for e in links)):
            return False
        jambs = [k for k in keys if k.startswith("swing-jamb:")]
        arms = [self.tip(k,link["startNodeId"],jamb=k in jambs) for k,link in zip(keys,links)]
        if not all(arms):
            return False
        center = point(self.nodes[mid]["position"])
        body = set().union(*(self.observed[k]["sourceIds"] for k in keys))
        if not body <= set(ids) or any(self.decisions[k]["reason"] == "source_bounded_composite_stock"
                                     for k in keys):
            return False
        extra = set(ids)-body
        if jambs:
            # A newly attached jamb can reuse a proved nested corner only
            # at its closed end. Check that corner without counting the jamb.
            if len(jambs)!=1 or len(ids)!=20:
                return False
            key, = jambs
            p,d,t,_ = arms.pop(keys.index(key))
            w = self.observed[key]
            ref, = self.decisions[key]["openingIds"]
            door = self.original[ref]
            hosts = door["hostWallIds"]
            u,v = pair(w)
            if (len(hosts)!=2 or self.rows[ref]["placementHostWallIds"]!=hosts
                    or door["evidence"]!="WallGapSwing" or door["kind"]!="Door"
                    or not door.get("swingObservations") or len(self.portals[ref])!=1
                    or self.portals[ref][0].get("connectionKind")!="DoorThreshold"
                    or len(w["sourceIds"])!=3 or set(w["sourceIds"])-set(door["sourceIds"])
                    or p!=v or not .25*t<=dist(u,v)<=1.5*t
                    or dist(u,pair(door)[hosts.index(key)])>.005*t
                    or dist(_scaled(p,d,t/2),center)>.01*t):
                return False
            if len(arms)==1:
                return self._jamb_cross(center,(p,d,t,key),arms[0],ids)
            if min(_dot(d,arm[1]) for arm in arms)>-.99999:
                return False
            prior = set(ids)-set().union(*(self.observed[arm[-1]]["sourceIds"] for arm in arms))
            corner = self._turn(arms,prior)
            return corner is not None and dist(center,corner)<=EPS
        hubs, original_hubs = [], []
        for i, arm in enumerate(arms):
            for other in arms[i+1:]:
                if _dot(arm[1],other[1]) < -.999999:
                    if len(arms) == 3:
                        continue
                    hub = self._straight([arm,other], extra)
                else:
                    opposite = next((q for q in arms if q!=arm and q!=other),None)
                    hub = self._turn([arm,other], extra,opposite)
                if hub is None:
                    return False
                hubs.append(hub)
                if not any(z[-1].startswith("frame-pier:") for z in (arm,other)):
                    original_hubs.append(hub)
        basis = original_hubs or hubs
        return (len(hubs)==len(arms)-1 and dist(center,tuple(sum(c)/len(c) for c in zip(*basis)))<=EPS
                and (len(basis)==len(hubs) or all(dist(h,center)<.02*min(a[2] for a in arms) for h in hubs)))

    def _overprints(self, key, candidates):
        """Distinct wall IDs count once only when the full inked segments coincide."""
        ids = self.observed[key]["sourceIds"]
        walls = {k for k in ids if _frame_layer(self.ink[k])[1]=="wall"}
        if len(walls)!=2 or not walls<=set(candidates):
            return None
        left,right = pair(self.observed[key])
        axis = _unit(left,right)
        def active(sid):
            return {tuple(sorted((x,y))) for x,y in _frame_paths(self.ink[sid])
                    if dist(x,y)>EPS and abs(cross(_unit(x,y),axis))<.005
                    and min(_dot(subtract(p,left),axis) for p in (x,y))<=.018*self.observed[key]["thickness"]
                    and max(_dot(subtract(p,right),axis) for p in (x,y))>=-.018*self.observed[key]["thickness"]}
        extra = set(candidates)-walls
        for k in extra:
            if (k not in self.decisions[key]["supportSourceIds"] or not active(k)
                    or sum(bool(active(k)&active(s)) and self.ink[s]["layer"]==self.ink[k]["layer"]
                           for s in walls)!=1):
                return None
        return extra

    def _cased(self, row, tips, old, *, pier_end=None):
        ids = row["sourceIds"]
        a,b = pair(row)
        axis, length = _unit(a,b), dist(a,b)
        observed = self.observed[row["hostWallId"]]
        t = observed["thickness"]
        eps = .02*t

        def uv(p):
            v = subtract(p,a)
            return _dot(v,axis), cross(axis,v)

        outer = observed["sourceIds"]
        if len(outer)>2:
            matched = [self._overprints(tips[i][-1],outer) for i in
                       ([pier_end] if pier_end is not None else [0,1])]
            extra = matched[0]
            if not extra or extra!=matched[-1]:
                return False
            outer = [key for key in outer if key not in extra]
        if (len(ids) != 8 or len(outer) != 2
                or row.get("hostWallIds") != [observed["id"]] or observed["body"] != "ParallelFaces"
                or observed.get("curve") or t <= 0 or abs(cross(_unit(*pair(observed)),axis)) > .0015
                or max(abs(uv(x)[1]) for x in pair(observed)) > eps):
            return False
        role = [_frame_layer(self.ink[k]) for k in ids + outer]
        if (len(set(g for g,_ in role)) != 1 or [r for _,r in role] != ["window"]*6+["stud"]*2+["wall"]*2
                or len({self.ink[k]["layer"] for k in ids[:6]}) != 1 or ids[:4] != sorted(ids[:4])):
            return False
        ranges = []
        for key in ids[:4]:
            s = self.ink[key]["shape"]
            if s["kind"] != "line":
                return False
            (x,y),(z,v) = sorted(map(uv,pair(s)))
            if abs(y-v) > eps or z-x < 2*t:
                return False
            ranges.append((x,z,(y+v)*.5))
        levels = sorted(r[2] for r in ranges)
        if (not levels[1] < 0 < levels[2] or any(y-x < eps for x,y in zip(levels, levels[1:]))):
            return False
        casings = []
        for casing,cap in zip(ids[4:6],ids[6:]):
            shape = self.ink[casing]["shape"]
            stud = self.ink[cap]["shape"]
            if (shape["kind"] != "polyline" or shape.get("filled") or len(shape["points"]) != 5
                    or shape["points"][0] != shape["points"][-1] or stud["kind"] != "line"):
                return False
            pts = [uv(point(p)) for p in shape["points"][:4]]
            (x0,_,_,x1),(y0,_,_,y1) = map(sorted,zip(*pts))
            if (not .15*t <= x1-x0 < .55*t or not .4*t <= y1-y0 < .85*t
                    or max(-y0,y1) > .46*t or abs(y0+y1) > .16*t
                    or max(abs(y0-levels[0]), abs(y1-levels[-1])) > eps
                    or not all(any(dist(p,(x,y)) <= eps for p in pts) for x in (x0,x1) for y in (y0,y1))
                    or any(min(abs(u-x),abs(v-y)) > eps for (x,y),(u,v) in _segments(pts))):
                return False
            casings.append((x0,x1,y0,y1,cap,casing))
        casings.sort()
        left, right = casings
        if (max(abs(left[0]), abs(right[1]-length), abs(left[2]-right[2]), abs(left[3]-right[3]),
                abs((left[1]-left[0])-(right[1]-right[0]))) > eps
                or any(max(abs(lo-left[1]), abs(hi-right[0])) > eps for lo,hi,_ in ranges)):
            return False
        for i, (p,d,width,key) in enumerate(tips):
            if pier_end is not None and i != pier_end:
                continue
            x = (0,length)[i]
            _,_,y0,y1,cap,casing = casings[i]
            u,v = sorted(map(uv,pair(self.ink[cap]["shape"])), key=lambda pos:pos[1])
            if (max(abs(x-u[0]),abs(x-v[0])) > eps or not .56*t <= v[1]-u[1] < .9*t
                    or u[1] > y0+eps or v[1] < y1-eps or abs(u[1]+v[1]-y0-y1) > 2*eps
                    or cap not in self.decisions[key]["supportSourceIds"]):
                return False
            rails = self.section(tips[i],(-axis[1],axis[0]))
            if not rails or {rails[0][2],rails[3][2]} != set(outer):
                return False
            deltas = [dist(uv(rails[1][-1]),u),dist(uv(rails[2][-1]),v)]
            if max(deltas)>eps:
                depth = [(uv(r[-1])[0]-x)*(1 if i==0 else -1) for r in rails[1:3]]
                reveal = casings[i][1]-casings[i][0]
                one = min(map(abs,depth))<=1e-6*t and max(deltas)<=1.001*t
                two = (abs(depth[0]-depth[1])<=1e-6*t and min(depth)>0
                       and max(depth)<=min(.20*t,.5*reveal) and max(abs(x-z[0]) for z in (u,v))<=1e-6*t)
                if (not key.startswith("frame-pier:") or not (one or two)
                        or any((self.ink[k].get("strokeWidth") or 0)<=0 for k in [cap,*ids[4:6]])
                        or len(self._physical_pens(key))!=4
                        or max(abs(uv(r[-1])[1]-z[1]) for r,z in zip(rails[1:3],(u,v)))>eps):
                    return False
            gap = _dot(subtract(pair(row)[i],p),d)
            reach = .018 if key.startswith("frame-pier:") else .0125
            if (gap < -.001*width or gap > reach*width or abs(uv(p)[1]) > .005*width
                    or (gap < -1e-6 and sum(abs(_dot(subtract(point(q),p),d)) <= 1e-6
                         for q in self.ink[casing]["shape"]["points"][:4]) != 2)):
                return False
        if old and old != row:
            ignore = {"start","end","sourceIds","placementHostWallIds","placementThreshold"}
            if ({k:v for k,v in row.items() if k not in ignore} != {k:v for k,v in old.items() if k not in ignore}
                    or old["placementHostWallIds"] or old.get("placementThreshold")):
                return False
            if old["sourceIds"] == ids:
                return pair(old) == pair(row)
            window = sorted(map(uv,pair(old)))
            if (old["sourceIds"] != ids[:4] or max(dist(window[0],(left[1],0)),
                                                   dist(window[1],(right[0],0))) > eps):
                return False
        return True

    def _composite(self, row, tips, old):
        panes = [p["observation"] for p in self.raw.get("windowPanes", []) if p["frameOpeningId"] == row["id"]]
        if (len(panes) != 2 or row.get("hostWallId") not in self.observed or pair(row) != pair(row["placementThreshold"])
                or any(p["hostWallIds"] != row["hostWallIds"] for p in panes)
                or self.page.get("windowPanes") != self.raw.get("windowPanes")
                or old and old != row and old != {**self.original[row["id"]], "placementHostWallIds": []}):
            return False
        # This frame is a distinct unit. Reuse the independent pane geometry
        # check with the frame's own ID instead of a corrected observation ID.
        if not _frame_geometry(dict(opening=row,depth=tips[0][2]), panes, self.ink, grouped=True):
            return False
        for p,d,t,key in tips:
            body = set(self.observed[key]["sourceIds"])
            if self.decisions[key]["reason"] != "source_bounded_composite_stock" or not body.intersection(row["sourceIds"]):
                return False
            # A measured T may split one face into two independently recorded
            # sections. A continuation must still meet the same end plane.
            faces = (body | set(self.decisions[key]["supportSourceIds"])) & set(row["sourceIds"])
            offsets = []
            for f in faces:
                shape = self.ink[f]["shape"]
                if shape["kind"] != "line":
                    return False
                u,v = sorted([subtract(x,p) for x in pair(shape)],key=lambda x:_dot(x,d))
                if abs(_dot(v,d)) > EPS or _dot(u,d) >= -EPS or abs(cross(d,subtract(u,v))) > EPS:
                    continue
                offsets.append(cross(d,v))
            if len(offsets) != 2 or max(abs(x-y) for x,y in zip(sorted(offsets),(-t/2,t/2))) > EPS:
                return False
        return True

    def window(self, edge, previous):
        if len(edge["openingIds"]) != 1:
            return False
        key, = edge["openingIds"]
        o = self.rows[key]
        owners = o["placementHostWallIds"]
        ids = o["sourceIds"]
        if (o != {**self.original[key],"placementHostWallIds":owners,"placementThreshold":o["placementThreshold"]}
                or not o["requiresReview"] or o["kind"] != "Window" or o.get("swingObservations") or o.get("hinge")
                or len(ids) != len(set(ids)) or set(ids)-self.ink.keys()
                or len(owners) != 2 or len(set(owners)) != 2 or edge["wallIds"]
                or edge.get("contributesWallMaterial") is not False or edge.get("addsWallMaterial")
                or edge["materialWallIds"] != owners or edge["connectionKind"] != "WindowThreshold"
                or edge["connectionId"] != "measured-frame:"+key or self.portals[key] != [edge]
                or endpoints(self.nodes,edge) != pair(o["placementThreshold"])
                or any(key in e["openingIds"] for e in self.page["exteriorConnections"]["edges"])):
            return False
        tips = [self.tip(k, edge[id_field]) for k,id_field in zip(owners,ENDS)]
        if not all(tips):
            return False
        (a,d,t,_),(b,n,h,_) = tips
        axis = _unit(a,b)
        if dist(a,b) < 1.5*max(t,h) or _dot(axis,d) < .999999 or _dot(axis,n) > -.999999:
            return False
        if abs(t-h) > .01*max(t,h) or not self.clear(bar(a,b,max(t,h)),key):
            if (o["evidence"]!="ExplicitWindowFrame" or abs(t-h)>.02*max(t,h)
                    or abs(cross(d,n))>1e-8 or abs(cross(d,subtract(b,a)))>.02*max(t,h)
                    or not all(k.startswith("frame-pier:") for k in owners)):
                return False
            center = _scaled(a,subtract(b,a),.5)
            corridor = [_scaled(center,d,_dot(subtract(q,center),d)) for q in (a,b)]
            if not self.clear(bar(*corridor,max(t,h)+abs(cross(d,subtract(b,a)))),key):
                return False
        prior = previous.get(key) if previous else None
        if o["evidence"] == "ExplicitWindowFrame":
            return self._cased(o,tips,prior)
        return o["evidence"] == "CompositeWindowFrame" and self._composite(o,tips,prior)


    def swing(self, key, hosted=False):
        """Check both returns and each leaf and arc independently of hosting."""
        o = self.rows[key]
        ids, swings = o["sourceIds"], o["swingObservations"]
        if ((not hosted and (o != {**self.original[key],"placementHostWallIds":[]}
                             or self.portals[key] or o.get("placementThreshold")))
                or o["kind"] != "Door" or o["operation"] != "Hinged" or not o["requiresReview"]
                or o.get("hostWallIds") or o.get("hostWallId") or o.get("physicalJambs")
                or len(swings) not in (1,2) or o["hinge"] != swings[0]["hinge"]
                or len(ids) != len(set(ids)) or any(not k.startswith("pdf:") or ":clip:" in k
                    or not self.ink[k].get("strokeWidth", 0) > 0 for k in ids)):
            return False
        start,end = pair(o)
        axis = _unit(start,end)
        length = dist(start,end)
        latched = []
        for j,s in enumerate(swings):
            arc_id, leaf_ids = s["arcSourceId"], s["openLeafSourceIds"]
            if (len(leaf_ids) != 1 or arc_id not in ids or leaf_ids[0] not in ids
                    or s.get("closedLeafSourceIds") or s.get("segmentSourceIds")):
                return False
            h,u,v = [point(s[k]) for k in ("hinge","openTip","closedTip")]
            radius = dist(h,u)
            tol = s["leafTolerance"]
            d = _unit(h,v)
            arc = self.ink[arc_id]["shape"]
            leaf = self.ink[leaf_ids[0]]["shape"]
            if (not 0 < tol <= .0031*radius or abs(dist(h,v)-radius) > tol
                    or not .76*length <= radius*len(swings) < length
                    or dist(h,(start,end)[j]) > .26*radius or _dot(axis,d)*(-1)**j < .99998
                    or leaf["kind"] != "line" or min(max(dist(h,p),dist(u,q))
                        for p,q in (pair(leaf),pair(leaf)[::-1])) > tol):
                return False
            if arc["kind"] == "arc":
                if point(arc["center"]) != h or abs(arc["radius"]-radius) > EPS:
                    return False
                angles = [arc["startAngle"],arc["startAngle"]+arc["sweep"]]
                ends = [_scaled(h,(cos(a),sin(a)),radius) for a in angles]
                if not (.3 < abs(arc["sweep"]) < 1.2 if len(swings)==2 else abs(abs(arc["sweep"])-1.5708)<.01):
                    return False
            elif arc["kind"] == "polyline" and not arc.get("filled") and len(swings)==1:
                pts = list(map(point,arc["points"]))
                if (len(set(pts)) < 6 or any(abs(dist(h,p)-radius)>tol for p in pts)
                        or any(dist(p,q) > .35*radius for p,q in zip(pts,pts[1:]))):
                    return False
                ends = pts[0],pts[-1]
            else:
                return False
            if min(max(dist(u,p),dist(v,q)) for p,q in (ends,ends[::-1])) > tol:
                return False
            latched.append(v)
        if len(swings) == 2:
            if dist(*latched) > tol or swings[0]["arcSourceId"] == swings[1]["arcSourceId"]:
                return False
        elif abs(_dot(d,_unit(h,u))) > .01 or dist(v,end) > .26*radius:
            return False
        caps = []
        for tip in (start,end):
            spans, source_points = [], []
            for sid in ids:
                shape = self.ink[sid]["shape"]
                if shape["kind"] != "line":
                    continue
                a,b = [subtract(p,tip) for p in pair(shape)]
                if max(abs(_dot(axis,a)),abs(_dot(axis,b))) <= tol:
                    spans.append(sorted((cross(axis,a),cross(axis,b))))
                    source_points.extend(pair(shape))
            if len(spans) < 3:
                return False
            lo,hi = min(x for x,y in spans), max(y for x,y in spans)
            if (abs(hi+lo)>tol or not .06*length < hi-lo < .5*length
                    or interval_union(spans) < hi-lo-tol):
                return False
            pts = sorted(source_points,key=lambda p:cross(axis,subtract(p,tip)))
            if dist(tip, _scaled(pts[0],subtract(pts[-1],pts[0]),.5)) > tol:
                return False
            caps.append((pts[0],pts[-1]))
        # Measure all four jamb corners. A center-to-center rectangle tilts
        # the end planes when the two observed returns differ in depth.
        (a,b),(c,d) = caps
        return abs(dist(a,b)-dist(c,d)) <= tol and self.clear(polygon([a,c,d,b]),key)


    def _pane(self, row, tips):
        """A two-rail pane must have extensions and outer faces at BOTH end stations."""
        a,b = pair(row)
        length = dist(a,b)
        axis = _unit(a,b)
        width = tips[0][2]
        eps = length*.0001
        ids = row["sourceIds"]
        pen = self.ink[ids[0]]["strokeWidth"]
        layer = self.ink[ids[0]]["layer"]
        if (length <= EPS or len(ids)!=4 or not layer or pen<=0 or row.get("hinge")
                or row.get("swingObservations") or row["operation"] != "Fixed"):
            return False
        left,right = [_dot(subtract(t[0],a),axis) for t in tips]
        if (max(abs(cross(subtract(t[0],a),axis)) for t in tips) > .001*width
                or abs(left+right-length) > length*.001 or not .04*length <= -left < .46*length):
            return False
        rails = []
        for key,p in self.ink.items():
            if (p["shape"]["kind"] != "line" or not key.startswith("pdf:") or ":clip:" in key
                    or p.get("layer") != layer or abs((p.get("strokeWidth") or 0)-pen) > .01*pen):
                continue
            (x,y),(u,v) = sorted((_dot(q,axis),cross(axis,q)) for q in
                                 (subtract(pt,a) for pt in pair(p["shape"])))
            rails.append((key,x,y,u,v))
        def levels(lo,hi,inner=False):
            return sorted((y+v)/2 for k,x,y,u,v in rails if (not inner or k in ids)
                          and max(abs(x-lo),abs(u-hi),abs(y-v)) <= eps)
        inner = levels(0,length,True)
        faces = levels(left,right)
        if (len(inner)!=2 or len(faces)!=2 or inner[1]-inner[0] < pen
                or inner[0]-faces[0] < pen or faces[1]-inner[1] < pen
                or abs(sum(faces)) > eps or abs(faces[1]-faces[0]-width) > width*.001):
            return False
        for x in (0,length):
            if not any(k in ids and max(abs(l-x),abs(r-x),abs(min(y,v)-inner[0]),
                       abs(max(y,v)-inner[1])) <= eps for k,l,y,r,v in rails):
                return False
        for ends in [(left,0),(length,right)]:
            ext = levels(*ends)
            if len(ext)!=2 or max(abs(x-y) for x,y in zip(inner,ext)) > eps:
                return False
        return True

    def _tagged_leaf(self, swing, ids):
        arc_id = swing["arcSourceId"]
        panel_id, = swing["openLeafSourceIds"]
        arc, panel = [self.ink[k]["shape"] for k in (arc_id,panel_id)]
        layer = self.ink[arc_id]["layer"]
        if (not {arc_id,panel_id}<=ids or self.ink[panel_id]["layer"]!=layer
                or not re.search(r"(?:^|[\W_])doors?(?:$|[\W_])",layer,re.I)
                or re.search(r"cabinet|fixture|furniture|casework|shower|wardrobe",layer,re.I)
                or arc["kind"]!="arc" or panel["kind"]!="polyline" or panel["filled"]
                or swing.get("segmentSourceIds") or swing.get("closedLeafSourceIds")):
            return None
        r,h = arc["radius"],point(arc["center"])
        u,v = point(swing["openTip"]),point(swing["closedTip"])
        corners = list(map(point,panel["points"]))
        if len(corners)==5 and corners[0]==corners[-1]:
            corners.pop()
        elif not panel["closed"] or len(corners)!=4:
            return None
        eps = .005*r
        tips = [_scaled(h,(cos(a),sin(a)),r) for a in (arc["startAngle"],arc["startAngle"]+arc["sweep"])]
        if (not 8<=r<=60 or point(swing["hinge"])!=h or abs(swing["leafTolerance"]-r/16)>EPS
                or min(max(dist(u,x),dist(v,y)) for x,y in (tips,tips[::-1]))>EPS):
            return None
        i, = [i for i,p in enumerate(corners) if dist(p,h)<=.017*r]
        pivot = corners[i]
        near,far = sorted((corners[(i+1)%4],corners[i-1]),key=lambda p:dist(p,pivot))
        short,long = _unit(pivot,near),_unit(pivot,far)
        t,L = dist(pivot,near),dist(pivot,far)
        full = 83<=abs(degrees(arc["sweep"]))<=91
        if (not .022*r<=t<=.07*r or abs(L-r)>.018*r or abs(_dot(short,long))>.022
                or abs(_dot(subtract(corners[(i+2)%4],far),long))>.022*t
                or max(dist(u,corners[(i+2)%4]),dist(corners[(i+2)%4],_scaled(far,short,t)))>eps
                or abs(dist(pivot,v)-L)>eps or full and dist(v,_scaled(pivot,short,L))>eps
                or not full and (not 25<=abs(degrees(arc["sweep"]))<=75
                                  or min(_dot(subtract(v,pivot),w) for w in (long,short))<=0)):
            return None
        tags = []
        for sid in ids-{arc_id,panel_id}:
            z = self.ink[sid]
            shape = z["shape"]
            pen = (z.get("strokeWidth") or 0)/t
            if (z.get("layer")!=layer or shape["kind"]!="polyline" or shape["filled"]
                    or not .03<=pen<=.25 or not 7<=len(shape["points"])<=60):
                continue
            x,y = [[_dot(subtract(point(p),pivot),w)/t for p in shape["points"]] for w in (long,short)]
            if (.08<=min(x) and max(x)<=2.35 and .05<=min(y) and max(y)<=.95
                    and .32<=max(x)-min(x)<=.60 and .56<=max(y)-min(y)<=.80):
                tags.append((sid,(max(x)+min(x))/2,(max(y)+min(y))/2,pen))
        (k,a,b,c),(j,x,y,z) = tags
        if not .5<=abs(a-x)<=.82 or abs(b-y)>=.08 or abs(c-z)>=max(c,z)*.1:
            return None
        inset = near if not full and (self.ink[panel_id].get("strokeWidth") or 0)>0 else None
        return pivot,u,v,L,full,{k,j,arc_id,panel_id},inset

    def layered_swing(self, key):
        o = self.original[key]
        row = self.rows[key]
        ids = set(o["sourceIds"])
        swings = o["swingObservations"]
        hosted = bool(row["placementHostWallIds"])
        expected = dict(o,placementHostWallIds=row["placementHostWallIds"])
        if hosted:
            expected["placementThreshold"] = row["placementThreshold"]
        if (not re.fullmatch(rf"capped-layered:{self.raw['pageNumber']}:[1-9]\d*",key)
                or o.get("hostWallIds") or o.get("hostWallId") or o["kind"]!="Door"
                or o["evidence"]!="CappedLayeredSwing" or o["operation"]!="Hinged"
                or not o["requiresReview"] or row!=expected or not 1<=len(swings)<=2
                or o["hinge"]!=swings[0]["hinge"] or o["sourceIds"]!=sorted(ids)
                or any(not k.startswith("pdf:") or ":clip:" in k for k in ids)
                or hosted!=bool(self.portals[key]) or hosted and (len(self.portals[key])!=1
             or self.portals[key][0].get("connectionId")!="framed-portal:"+key)):
            return False
        leaves = [self._tagged_leaf(s,ids) for s in swings]
        if not all(leaves):
            return False
        pivot,u,v,L,full,used,inset = leaves[0]
        stop = v
        if len(leaves)==2:
            stop,w,z,h,other,sources,_ = leaves[1]
            if (not full or not other or abs(h-L)>.01*L or dist(v,z)>.005*L or used&sources
                    or _dot(_unit(pivot,u),_unit(stop,w))<.99 or _dot(_unit(pivot,v),_unit(stop,z))>-.999):
                return False
            used |= sources
        a,b = pair(o)
        d = _unit(a,b)
        strokes = [(k,x,y) for k in ids-used if _frame_layer(self.ink[k])[1]=="wall"
                   for x,y in _frame_paths(self.ink[k]) if dist(x,y)>EPS]
        expected = sum(l[3] for l in leaves)
        if _dot(d,_unit(pivot,v))<.998:
            return False
        if inset is not None and abs(_dot(d,subtract(pivot,a)))>.005*L:
            # A rebated partial leaf must actually reach the same edge
            # of both caps. The angle alone cannot supply either jamb.
            edge = []
            for tip,at in [(a,inset),(b,v)]:
                k,x,y, = [(k,x,y) for k,x,y in strokes if dist(_scaled(x,subtract(y,x),.5),tip)<EPS][0]
                pen = self.ink[k].get("strokeWidth") or 0
                p = min((x,y),key=lambda q:dist(at,q))
                if pen<=0 or dist(p,at)>(.002*L if tip==a else min(.5*pen,.013*L)):
                    return False
                edge.append(p)
            if (abs(_dot(subtract(edge[1],v),_unit(inset,v)))>.002*L
                    or abs(_dot(_unit(*edge),_unit(edge[0],a)))>.003):
                return False
            pivot,stop,expected = inset,edge[1],dist(inset,v)
        if abs(expected-dist(a,b))>.009*L:
            return False
        widths, layers = [], set()
        for tip,at,out in ((a,pivot,(-d[0],-d[1])),(b,stop,d)):
            k,x,y = [(k,x,y) for k,x,y in strokes if dist(_scaled(x,subtract(y,x),.5),tip)<EPS][0]
            t = dist(x,y)
            axis = _unit(x,y)
            if (not .085*L<=t<=.28*L or abs(_dot(axis,d))>.035
                    or abs(cross(subtract(at,x),axis))>.005*L
                    or not -.008*L<=_dot(subtract(at,x),axis)<=t+.008*L):
                return False
            used.add(k)
            widths.append(t)
            layers.add(self.ink[k]["layer"])
            returns = {j for j,p,q in strokes for m,n in ((p,q),(q,p))
                       if self.ink[j]["layer"]==self.ink[k]["layer"]
                       and (self.ink[j].get("strokeWidth") or self.ink[k].get("strokeWidth")
                            or self._pen(k,x,y,t) or self._pen(j,m,n,t))
                       and min(dist(x,m),dist(y,m))<=.005*L and _dot(subtract(n,m),out)>.12*t
                       and abs(cross(subtract(n,m),out))<min(.06*_dot(subtract(n,m),out),
                                                              max(.03*_dot(subtract(n,m),out),.0025*L))}
            if not returns:
                return False
            used.update(returns)
        return (ids==used and len(layers)==1 and max(widths)<=1.15*min(widths)
                and self.clear(bar(_scaled(a,d,.005*L),_scaled(b,d,-.005*L),.92*min(widths)),key))

    def bypass(self, key):
        """Recover both panels and both casing planes, independently of walls."""
        o,row = self.original[key],self.rows[key]
        ids = o["sourceIds"]
        owners = row["placementHostWallIds"]
        expected = dict(o,placementHostWallIds=owners)
        if owners:
            expected["placementThreshold"]=row["placementThreshold"]
        if (not re.fullmatch(rf"capped-bypass:{self.raw['pageNumber']}:[1-9]\d*",key)
                or o["kind"]!="Door" or o["operation"]!="Sliding" or not o["requiresReview"]
                or o["evidence"]!="CappedBypassDoor" or o.get("hinge") or o.get("swingObservations")
                or o.get("hostWallIds") or o.get("hostWallId") or row!=expected
                or len(ids)!=6 or len(set(ids))!=6 or any(":clip:" in k or not k.startswith("pdf:") for k in ids)
                or bool(owners)!=bool(self.portals[key])):
            return False
        native = [self.ink[k] for k in ids]
        caps = [_frame_layer(k) for k in native[:4]]
        if [r for g,r in caps]!=["wall","wall","stud","stud"] or len({g for g,r in caps})!=1:
            return False
        group = caps[0][0]
        panels = []
        for p in native[-2:]:
            shape = p["shape"]
            if (p["layer"]!=native[-1]["layer"] or not re.fullmatch(re.escape(group)+r"doors?",p["layer"],re.I)
                    or shape["kind"]!="polyline" or shape["filled"]):
                return False
            v = list(map(point,shape["points"]))
            if len(v)==5 and v[0]==v[-1]:
                v.pop()
            elif len(v)!=4 or not shape["closed"]:
                return False
            a,x,b,y = v
            if dist(a,x)<dist(a,y):
                x,y = y,x
            length,width = dist(a,x),dist(a,y)
            n = _unit(a,x)
            if (not 8<=length<=180 or not .022<=width/length<=.12
                    or abs(_dot(subtract(y,a),n))>.025*width or dist(b,_scaled(x,subtract(y,a),1))>.025*width):
                return False
            panels.append((tuple(sum(q)/4 for q in zip(*v)),length,width,n))
        (p,l,w,d),(q,m,h,v) = panels
        if _dot(d,subtract(q,p))<0:
            d = (-d[0],-d[1])
        t = min(w,h)
        pens = [p["strokeWidth"] for p in native[-2:] if p.get("strokeWidth")]
        if (not pens or abs(cross(d,v))>.003 or abs(l-m)>.025*l or abs(w-h)>.04*t
                or not .05<=((l+m)*.5-_dot(subtract(q,p),d))/min(l,m)<=.34
                or abs(abs(cross(d,subtract(q,p)))-.5*(h+w))>.04*t):
            return False
        widths = []
        for i,z in enumerate((_scaled(p,d,-l/2),_scaled(q,d,m/2))):
            lengths=[]
            for j in (i,i+2):
                (x,y), = [(x,y) for x,y in _frame_paths(native[j]) if dist(x,y)>EPS
                          and abs(_dot(_unit(x,y),d))<=.015
                          and max(abs(_dot(subtract(v,z),d)) for v in (x,y))<=.04*t]
                depth = dist(x,y)
                mid = _scaled(x,subtract(y,x),.5)
                pen = native[j].get("strokeWidth")
                if not pen:
                    pen, = [w["width"] for w in self.raw["finishVisibility"]["localPens"]
                            if w["sourceId"]==ids[j] and subsegment((x,y),pair(w))
                            and self._pen(ids[j],x,y,depth if j==i else lengths[0])]
                if (abs(_dot(_unit(x,y),d))>.015 or max(abs(_dot(subtract(v,z),d)) for v in (x,y))>.04*t
                        or abs(cross(d,subtract(mid,z)))>.9*t):
                    return False
                if j==i:
                    if (dist(mid,pair(o)[i])>EPS or not .06<=pen/depth<=.2 or not 1.95<=depth/t<=3.6
                            or any(abs(cross(d,subtract(x,mid)))+.5*y>.55*depth for x,_,y,_ in panels)):
                        return False
                elif (not .012<=pen/depth<=.075 or not .62<=depth/lengths[0]<.86
                      or abs(cross(d,subtract(mid,pair(o)[i])))>.05*lengths[0]
                      or any(abs(k-pen)>.1*k for k in pens)):
                    return False
                lengths.append(depth)
            widths.append(lengths)
        (w0,s0),(w1,s1) = widths
        a,b = pair(o)
        if (abs(w0-w1)>.13*w0 or abs(s0-s1)>.03*t or abs(cross(d,subtract(b,a)))>.16*t
                or not self.clear(bar(_scaled(a,d,.05*t),_scaled(b,d,-.05*t),.95*min(w0,w1)),key)):
            return False
        if not owners:
            return True
        edge, = self.portals[key]
        if (edge["connectionId"]!="bypass-portal:"+key or edge["connectionKind"]!="DoorThreshold"
                or edge["wallIds"] or edge["materialWallIds"]!=owners or len(set(owners))!=2
                or edge["openingIds"]!=[key] or edge["contributesWallMaterial"] is not False
                or endpoints(self.nodes,edge)!=pair(row["placementThreshold"]) or pair(row["placementThreshold"])!=(a,b)):
            return False
        for i,(owner,node) in enumerate(zip(owners,ENDS)):
            tip,axis,width,part = self.tip(owner,edge[node])
            if (tip!=(a,b)[i] or _dot(axis,d)*(1 if i==0 else -1)<.999999
                    or abs(width-widths[i][0])>.02*width
                    or not {ids[i],ids[i+2]}<=set(self.decisions[part]["supportSourceIds"])):
                return False
        return self.clear(bar(a,b,max(w0,w1)),key)

    def _cap(self, arm, pen):
        tip,axis,t,owner = arm
        eps = .001*t
        spans, weights = set(), []
        for key in self.decisions[owner]["supportSourceIds"]:
            src = self.ink[key]
            weight = src.get("strokeWidth") or 0
            if (not key.startswith("pdf:") or ":clip:" in key or weight < 1.25*pen
                    or src["shape"]["kind"]!="line"):
                continue
            ends = [subtract(q,tip) for q in pair(src["shape"])]
            if max(abs(_dot(q,axis)) for q in ends) <= eps:
                spans.add(tuple(sorted(cross(axis,q) for q in ends)))
                weights.append(weight)
        if len(spans)<3 or max(weights)>1.011*min(weights):
            return False
        edge = -.5*t
        for x,y in sorted(spans):
            if abs(x-edge)>eps or y-x<=eps:
                return False
            edge = y
        return abs(edge-.5*t)<=eps

    def _pen(self, sid, start, end, t):
        """A local pen receipt covers a specific original segment, never its whole path."""
        src = self.ink[sid]
        pen = src.get("strokeWidth")
        role = _frame_layer(src)[1]
        def valid(p):
            return isfinite(p) and (.01<=p/t<.06 if role=="stud" else .065<=p/t<.2)
        if pen is not None:
            return valid(pen)
        for q in (self.raw.get("finishVisibility") or {}).get("localPens",()):
            if q["sourceId"]!=sid or not valid(q["width"]):
                continue
            a,b = pair(q)
            if not subsegment([start,end],(a,b)) or dist(start,end)<4*q["width"]:
                continue
            if not any(subsegment((a,b),leg) for leg in _frame_paths(src)):
                continue
            low,high = sorted(dist(a,p) for p in (start,end))
            marks = q.get("marks",())
            if (any(not 0<=l<r<=dist(a,b)+EPS or r-l>16*q["width"] for l,r in marks)
                    or any(y>=x for (_,y),(x,_) in zip(marks,marks[1:]))):
                return False
            active = [(x,y) for x,y in marks if low<y and x<high]
            total = sum(min(high,y)-max(low,x) for x,y in active)
            if (all(y-x<=12*q["width"] for x,y in active) and total<=.2*(high-low)
                    or all(min(x-low,high-y)>=4*q["width"] for x,y in active) and total<=.1*(high-low)):
                return True
        return False

    def _physical_pens(self, key):
        a,b = pair(self.observed[key])
        t = self.observed[key]["thickness"]
        axis = _unit(a,b)
        rails = self.section((b,axis,t,key),(-axis[1],axis[0]))
        if not rails:
            return []
        visible = []
        for off,role,sid,x,y in rails:
            u = _unit(x,y)
            def project(p):
                return _scaled(x,u,_dot(subtract(p,x),u))
            if not subsegment([project(a),project(b)],(x,y)):
                return []
            if self._pen(sid,project(a),project(b),t):
                visible.append(role)
        return visible

    def _trimmed_hinge(self, key, axis, tip, end, t, swing):
        ids = self.decisions[key]["supportSourceIds"]
        h,u,v = [point(swing[k]) for k in ("hinge","openTip","closedTip")]
        delta = subtract(tip,end)
        offset = _dot(delta,axis)
        guard = max(0.,max(_dot(subtract(tip,q),axis) for q in bar(h,v,2*swing["leafTolerance"])))
        return (0<=offset<=.05*t and abs(cross(delta,axis))<EPS and abs(offset-guard)<1e-6
                and dist(h,tip)<=.55*t and _dot(_unit(h,v),axis)>.999 and _dot(subtract(u,tip),axis)>=0
                and {swing["arcSourceId"],*swing["openLeafSourceIds"]}<=set(ids))

    def _signed_pair(self, o, tips):
        """The two measured wall end caps can differ slightly in depth.
        Project both onto the common direction of the physical stock."""
        (a,d,t,left),(b,n,h,right) = tips
        if (o["kind"]!="Door" or o["operation"]!="Hinged" or not o["swingObservations"]
                or abs(cross(d,n))>1e-8 or _dot(d,n)>-.999999):
            return False
        if o["evidence"]=="WallGapSwing":
            s, = o["swingObservations"]
            sid, = s["openLeafSourceIds"]
            arc = self.ink[s["arcSourceId"]]["shape"]
            if (len(o["hostWallIds"])!=2 or not {sid,s["arcSourceId"]}<=set(o["sourceIds"])
                    or arc["kind"]!="arc" or point(arc["center"])!=point(s["hinge"])
                    or not 1.4<abs(arc["sweep"])<1.75 or abs(arc["radius"]-dist(*pair(o)))>.1*t
                    or point(o["hinge"])!=point(s["hinge"])):
                return False
            ends = [_scaled(point(s["hinge"]),(cos(theta),sin(theta)),arc["radius"]) for theta in
                    (arc["startAngle"],arc["startAngle"]+arc["sweep"])]
            if min(max(dist(x,point(s["openTip"])),dist(y,point(s["closedTip"])))
                   for x,y in [ends,ends[::-1]])>EPS:
                return False
        elif o["evidence"]!="CappedLayeredSwing" or not self.layered_swing(o["id"]):
            return False
        caps,group,used = [],set(),set()
        for (tip,axis,w,key),at in zip(tips,pair(o)):
            cap, = [(sid,x,y) for sid in o["sourceIds"] if _frame_layer(self.ink[sid])[1]=="wall"
                    for x,y in _frame_paths(self.ink[sid]) if dist(_scaled(x,subtract(y,x),.5),at)<=1e-6]
            sid,x,y = cap
            depth = dist(x,y)
            delta = subtract(at,tip)
            owner = self.observed[key]
            layer = self.ink[sid]["layer"]
            group.add(layer)
            fitted = (len(o["swingObservations"])==1 and
                      self._trimmed_hinge(key,axis,at,tip,depth,o["swingObservations"][0]))
            opposite = False
            if key.startswith("framed-stock:"):
                n = (-axis[1],axis[0])
                rails = self.section((tip,axis,w,key),n)
                if not rails or len(self._physical_pens(key))!=4 or dist(tip,at)>EPS or abs(w-depth)>EPS:
                    return False
                inset = [(j,l,r) for j in self.decisions[key]["supportSourceIds"]
                         if _frame_layer(self.ink[j])[1]=="stud" and self.ink[j].get("strokeWidth")
                         for l,r in _frame_paths(self.ink[j])
                         if all(abs(_dot(subtract(p,tip),axis))<=EPS and .28*w<=dist(p,tip)<.43*w
                                for p in (l,r)) and _dot(subtract(l,tip),subtract(r,tip))<0]
                if len(inset)!=1 or any(min(dist(z,q[-1]) for z in inset[0][1:])>EPS for q in rails[1:3]):
                    return False
                opposite = True
            if (depth<=EPS or abs(w-depth)>.02*depth or abs(_dot(subtract(x,y),axis))>1e-6
                    or not fitted and not -.00000001<=_dot(delta,axis)<=.0125*depth or abs(cross(axis,delta))>.005*depth
                    or not .065<=(self.ink[sid].get("strokeWidth") or 0)/depth<.2
                    or not opposite and sid not in owner["sourceIds"]+self.decisions[key]["supportSourceIds"]):
                return False
            faces = []
            for corner in (x,y):
                choices = {j for j in owner["sourceIds"] if self.ink[j]["layer"]==layer and j!=sid
                           for u,v in _frame_paths(self.ink[j]) for l,r in ((u,v),(v,u))
                           if dist(corner,l)<=1e-6 and _dot(subtract(tip,r),axis)+1e-6>=dist(*pair(owner))
                           and abs(cross(axis,_unit(l,r)))<=.005}
                if not choices:
                    return False
                faces.append(choices)
            if len(faces[0]|faces[1])<2:
                return False
            used.add(sid)
            caps.append(cap)
        c = _scaled(pair(o)[0],subtract(*pair(o)[::-1]),.5)
        half = max(abs(cross(subtract(z,c),d)) for _,x,y in caps for z in (x,y))
        widths = [dist(x,y) for _,x,y in caps]
        m = max(widths)
        gap = subtract(*pair(o)[::-1])
        return (len(group)==1 and len(used)==2 and abs(widths[0]-widths[1])<=.025*m
                and 3.5*m<=_dot(gap,d)<=18*m and abs(cross(gap,d))<=.02*m
                and self.clear(bar(*[_scaled(c,d,_dot(subtract(p,c),d)) for p in (a,b)],2*half),o["id"]))

    def composite_portal(self, edge, previous):
        key, = edge["openingIds"]
        o = self.rows[key]
        ids, owners = o["sourceIds"], o["placementHostWallIds"]
        framed = o["evidence"] in ("WallGapSwing","CappedLayeredSwing")
        prefix = ("frame-pier:","frame-turn:","framed-stock:") if framed else "composite-stock:"
        portal = "framed-portal:" if framed else "composite-portal:"
        if (o != {**self.original[key],"placementHostWallIds":owners,"placementThreshold":o["placementThreshold"]}
                or not o["requiresReview"] or not ids or len(ids)!=len(set(ids)) or set(ids)-self.ink.keys()
                or len(owners)!=2 or len(set(owners))!=2 or not all(k.startswith(prefix) for k in owners)
                or edge["wallIds"] or edge.get("contributesWallMaterial") is not False or edge.get("addsWallMaterial")
                or edge["materialWallIds"]!=owners or edge["connectionKind"]!=o["kind"]+"Threshold"
                or edge["connectionId"]!=portal+key or self.portals[key]!=[edge]
                or endpoints(self.nodes,edge)!=pair(o["placementThreshold"])
                or any(key in e["openingIds"] for e in self.page["exteriorConnections"]["edges"])):
            return False
        if previous and key in previous and previous[key] != {**self.original[key],"placementHostWallIds":[]} and previous[key]!=o:
            return False
        tips = [self.tip(k,edge[field]) for k,field in zip(owners,ENDS)]
        if not all(tips):
            return False
        (a,d,t,_),(b,n,h,_) = tips
        axis = _unit(*pair(o))
        if framed and (o["evidence"]=="CappedLayeredSwing" or any(k.startswith("frame-turn:") for k in owners)
                       or max(map(dist,(a,b),pair(o)))>1e-6):
            return self._signed_pair(o,tips)
        if (abs(t-h) > .002*max(t,h) or dist(a,b)<1.5*max(t,h) or _dot(d,axis)<.999999
                or _dot(n,axis)>-.999999 or abs(cross(subtract(b,a),axis))>.003*max(t,h)):
            return False
        if framed:
            return (o["kind"]=="Door" and abs(t-h)<=1e-6 and max(map(dist,(a,b),pair(o)))<=1e-6
                    and self.clear(bar(a,b,t),key) and all(self._signed_stop(o,arm) for arm in tips))
        if (o["kind"],o["evidence"]) == ("Door","CompositeJambSwing"):
            for p,q in zip((a,b),pair(o)):
                if abs(_dot(subtract(p,q),axis)) > .001*t or abs(cross(subtract(p,q),axis)) > .002*t:
                    return False
            pen = self.ink[o["swingObservations"][0]["arcSourceId"]]["strokeWidth"]
        elif (o["kind"],o["evidence"]) == ("Window","FiniteWindowAssembly") and self._pane(o,tips):
            pen = self.ink[ids[0]]["strokeWidth"]
        else:
            return False
        # Width and axis can differ slightly. Check the exact four face corners.
        lane = polygon([_scaled(p,(-u[1],u[0]),side*w/2)
                        for p,u,w,_ in tips for side in (-1,1)])
        return pen>0 and all(self._cap(tip,pen) for tip in tips) and self.clear(lane,key)


    def turn_stock(self, key):
        """A doubly returned stock or a framed length ending on its signed jamb."""
        s,w,b,d = self.observed[key],self.walls[key],self.barriers[key],self.decisions[key]
        a,z = pair(s)
        t,ids,proof = s["thickness"],s["sourceIds"],d["supportSourceIds"]
        if (not re.fullmatch(rf"frame-turn:{self.raw['pageNumber']}:[1-9]\d*",key)
                or t<=EPS or not 1.08*t<=dist(a,z)<=49*t or d["status"]!="Ready" or w["decision"]!=d
                or d["reason"]!="source_bounded_framed_stock" or d.get("placementExtent")
                or w["openingIntervals"] or s["body"]!="ParallelFaces" or w["body"]!=s["body"]
                or w.get("curve") or s.get("curve") or len(w["spans"])!=1 or w["spans"]!=b["spans"]
                or pair(w["spans"][0])!=(a,z) or pair(w["centerLine"])!=(a,z)
                or w["thickness"]!=t or b["thickness"]!=t or w["sourceIds"]!=ids or b["sourceIds"]!=ids
                or len(ids)!=4 or ids!=sorted(set(ids)) or set(ids)&set(proof)
                or proof!=sorted(set(proof)) or set(ids+proof)-self.ink.keys()):
            return False
        visible = self._physical_pens(key)
        if visible.count("stud")!=2 or "wall" not in visible:
            return False
        used,doors=set(),0
        for end,tail in [(a,z),(z,a)]:
            axis = _unit(tail,end)
            side = -axis[1],axis[0]
            rails = self.section((end,axis,t,key),side)
            if not rails or not .588<=rails[2][0]-rails[1][0]<=.876:
                return False
            turns = []
            for i,j in ((0,1),(3,2)):
                outer,inner = rails[i][-1],rails[j][-1]
                if (abs(_dot(subtract(outer,end),axis))>.018*t
                        or not .06*t<=_dot(subtract(inner,outer),axis)<=.24*t):
                    continue
                witnesses = []
                for idx in (i,j):
                    hits = [(k,x,y) for k in ids+proof
                            if _frame_layer(self.ink[k])==_frame_layer(self.ink[rails[idx][2]])
                            for l,r in _frame_paths(self.ink[k]) for x,y in ((l,r),(r,l))
                            if dist(x,y)>.38*t and dist(x,rails[idx][-1])<=.018*t
                            and _dot(_unit(x,y),side)*(1 if i else -1)>.99998]
                    if len(hits)==1:
                        witnesses.append(hits[0][0])
                if len(witnesses)==2:
                    turns.append(witnesses)
            if len(turns)==1:
                used.update(set(turns[0])&set(proof))
                continue
            matches = []
            for o in self.original.values():
                if (o["kind"]!="Door" or o["evidence"]!="WallGapSwing" or len(o["swingObservations"])!=1
                        or not 3.98*t<=dist(*pair(o))<=10.21*t or len(o["hostWallIds"])!=2):
                    continue
                p,q = sorted(pair(o),key=lambda x:dist(x,end))
                if (dist(p,end)>.0125*t or abs(cross(subtract(q,p),axis))>.021*t
                        or not {rails[0][2],rails[3][2]}<=set(o["sourceIds"])):
                    continue
                swing, = o["swingObservations"]
                receipt = {swing["arcSourceId"],*swing["openLeafSourceIds"]}
                if not receipt<=set(proof)&set(o["sourceIds"]):
                    continue
                for i in (0,1):
                    caps = [k for k in ids+proof if _frame_layer(self.ink[k])==_frame_layer(self.ink[rails[i][2]])
                            and (i or k in o["sourceIds"]) and self.ink[k].get("strokeWidth")
                            for x,y in _frame_paths(self.ink[k])
                            if max(abs(_dot(subtract(v,p),axis)) for v in (x,y))<1e-6
                            and min(max(dist(l,rails[i][-1]),dist(r,rails[3-i][-1]))
                                    for l,r in ((x,y),(y,x)))<.018*t]
                    if len(caps)!=1:
                        break
                    receipt.add(caps[0])
                else:
                    matches.append(receipt)
            if len(matches)!=1 or doors:
                return False
            used.update(matches[0]&set(proof))
            doors+=1
        leftover = set(proof)-used
        if len(leftover)==1:
            mark = self.ink[next(iter(leftover))]
            shape = mark["shape"]
            if (re.search(r"(?:^|[\W_])dimensions?$",mark.get("layer") or "",re.I)
                    and shape["kind"]=="polyline" and shape.get("filled") and shape["closed"]
                    and 4<=len(shape["points"])<=12):
                pts = [point(q) for q in shape["points"]]
                n = _unit(a,z)
                xs = [_dot(subtract(q,a),n) for q in pts]
                ys = [cross(n,subtract(q,a)) for q in pts]
                size = max(max(xs)-min(xs),max(ys)-min(ys))
                if min(xs)<t or max(xs)>dist(a,z)-t or not 0<size<=.025*t:
                    return False
                for pen in self.raw["finishVisibility"]["localPens"]:
                    if pen["sourceId"] not in {r[2] for r in rails[1:3]} or pen["width"]<size:
                        continue
                    p,q = pair(pen)
                    a0,a1 = sorted(_dot(subtract(x,p),n) for x in pts)[::len(pts)-1]
                    m = tuple(sorted((abs(a0),abs(a1))))
                    if (max(abs(cross(n,subtract(x,p))) for x in pts)<=pen["width"]*.5
                            and any(dist(m,pair_)<=1e-7 for pair_ in pen.get("marks",()))):
                        return True
                return False
        if len(visible)==4:
            # A CAD exporter can stroke the same segment as a standalone
            # line and again as a polyline. Keep the second pen as proof
            # only if its full endpoints and layer exactly coincide.
            for duplicate in list(leftover):
                matching = [(x,y) for j in ids if self.ink[j]["layer"]==self.ink[duplicate]["layer"]
                            for x,y in _frame_paths(self.ink[j])
                            if dist(x,y)>EPS and abs(cross(_unit(x,y),_unit(a,z)))<.005
                            and any({x,y}=={u,v} for u,v in _frame_paths(self.ink[duplicate]))]
                if len(matching)==1:
                    x,y = matching[0]
                    n = _unit(x,y)
                    if self._pen(duplicate,*[_scaled(x,n,_dot(subtract(q,x),n)) for q in (a,z)],t):
                        leftover.remove(duplicate)
            if len(leftover)==2 and not doors and self._leader(leftover,a,z,t,bay=rails[1:3]):
                leftover.clear()
        return not leftover

    def pier(self, key):
        """A pier needs four independently recorded rails and an actual stop at each end."""
        s, w, d = self.observed[key], self.walls[key], self.decisions[key]
        t, ids, proof = s["thickness"], s["sourceIds"], d["supportSourceIds"]
        a,b = pair(s)
        if (not re.fullmatch(rf"frame-pier:{self.raw['pageNumber']}:[1-9]\d*",key)
                or d["status"]!="Ready" or w["decision"]!=d or d.get("placementExtent")
                or d["reason"]!="source_bounded_framed_stock" or w["body"]!="ParallelFaces"
                or s["body"]!=w["body"] or w["sourceIds"]!=ids or w["thickness"]!=t or t<=EPS
                or len(ids)!=4 or sorted(set(ids))!=ids or sorted(set(proof))!=proof or len(proof)<2
                or set(ids)&set(proof) or set(ids+proof)-self.ink.keys()
                or w["openingIntervals"] or w.get("curve") or (a,b)!=pair(w["centerLine"])
                or len(w["spans"])!=1 or pair(w["spans"][0])!=(a,b)
                or not .5*t<=dist(a,b)<=28*t
                or dist(a,b)>16.1*t and len(self._physical_pens(key))!=4):
            return False
        used, windows, signed = set(), 0, 0
        hosts,blind = set(),[]
        for o in self.original.values():
            if o["evidence"]!="CappedBypassDoor" or key not in self.rows[o["id"]]["placementHostWallIds"]:
                continue
            i = self.rows[o["id"]]["placementHostWallIds"].index(key)
            anchor = pair(o)[i]
            if (anchor not in (a,b) or len(proof)!=6 or len(self._physical_pens(key))!=4
                    or not 4<=dist(*pair(o))/t<=15 or not self.bypass(o["id"])):
                return False
            away = b if a==anchor else a
            n = _unit(anchor,away)
            far = self.section((away,n,t,key),(-n[1],n[0]))
            for q in far:
                hits = [k for k in proof if _frame_layer(self.ink[k])==_frame_layer(self.ink[q[2]])
                        for x,y in _frame_paths(self.ink[k]) if min(dist(x,q[-1]),dist(y,q[-1]))<1e-6*t
                        and dist(x,y)>=.3*t and abs(_dot(_unit(x,y),n))<1e-6]
                if (len(hits)!=1 or not .6<=dist(q[-1],q[-2])/t<=1.75
                        or dist(anchor,q[-2])>.5*t+1e-6):
                    return False
                used.update(hits)
            return used|{o["sourceIds"][i],o["sourceIds"][i+2]}==set(proof)
        for tip,other in ((a,b),(b,a)):
            axis = _unit(other,tip)
            side = -axis[1],axis[0]
            arm = tip,axis,t,key
            rails = self.section(arm,side)
            if not rails or not .62 <= rails[2][0]-rails[1][0] <= .82:
                return False
            candidates = []
            for o in self.original.values():
                src = o["sourceIds"]
                if o["evidence"]!="ExplicitWindowFrame" or o["kind"]!="Window" or len(src)!=8:
                    continue
                for j,pt in enumerate(pair(o)):
                    if (dist(pt,tip) <= .021*t and _dot(_unit(pt,pair(o)[1-j]),axis)>.9999
                            and self._cased(o,[arm,arm],None,pier_end=j)):
                        candidates.append((set(proof)&set(src[4:]),o["hostWallId"]))
            if candidates:
                if len(candidates)!=1 or len(candidates[0][0])!=2:
                    return False
                used.update(candidates[0][0])
                hosts.add(candidates[0][1])
                windows += 1
                continue
            stops = [self._signed_stop(o,arm) for o in self.original.values()
                     if o.get("evidence")=="WallGapSwing" and min(dist(pt,tip) for pt in pair(o))<=1e-6]
            if stops:
                if len(stops)!=1 or not stops[0]:
                    return False
                used.update(stops[0])
                signed += 1
                continue
            # On a blind side either transverse caps span each pair, or
            # both matching, offset faces turn together at their own ends.
            terminal = tip
            group = _frame_layer(self.ink[rails[0][2]])[0]
            transverse = [(k,x,y) for k in ids+proof if _frame_layer(self.ink[k])[0]==group
                          for u,v in _frame_paths(self.ink[k]) for x,y in ((u,v),(v,u))
                          if dist(x,y)>.35*t and _dot(_unit(x,y),side)>.9997]
            def cap(i):
                return {k for k,x,y in transverse if _frame_layer(self.ink[k])[1]==rails[i][1]
                        and max(dist(x,rails[i][-1]),dist(y,rails[3-i][-1]))<=.018*t
                        and max(abs(_dot(subtract(pt,tip),axis)) for pt in (x,y))<=.018*t}
            witness = [cap(0),cap(1)]
            if (not witness[0] and len(witness[1])==1 and len(self._physical_pens(key))==4
                    and all(abs(_dot(subtract(q[-1],tip),axis))<=.0125*t for q in rails)):
                # Both sides must stop in one plane. One outer corner
                # alone may be hidden by less than a quarter cap pen.
                station = rails[0][-1]
                if all(abs(_dot(subtract(q[-1],station),axis))<=EPS for q in rails):
                    def sized_cap(role):
                        for k,x,y in transverse:
                            if (_frame_layer(self.ink[k])[1]!=role or not self._pen(k,x,y,t)
                                    or max(abs(_dot(subtract(p,station),axis)) for p in (x,y))>EPS):
                                continue
                            if role=="stud":
                                if max(dist(x,rails[1][-1]),dist(y,rails[2][-1]))<=EPS:
                                    yield k
                            else:
                                inset = [_dot(subtract(x,station),side),
                                         _dot(subtract(rails[3][-1],y),side)]
                                if (abs(min(inset))<=EPS and .018*t<max(inset)<
                                        .25*(self.ink[k].get("strokeWidth") or 0)
                                        and _dot(subtract(rails[1][-1],x),side)>0
                                        and _dot(subtract(y,rails[2][-1]),side)>0):
                                    yield k
                    narrowed = [set(sized_cap(role)) for role in ("wall","stud")]
                    if all(len(q)==1 for q in narrowed):
                        witness = narrowed
            if not all(witness) and windows:
                for o in self.original.values():
                    if (o["evidence"]!="CappedLayeredSwing" or len(o["swingObservations"])!=1
                            or key not in self.rows[o["id"]]["placementHostWallIds"]):
                        continue
                    stop = min(pair(o),key=lambda p:dist(p,tip))
                    swing, = o["swingObservations"]
                    if not self._trimmed_hinge(key,axis,stop,tip,t,swing):
                        continue
                    witness = [{k for k,x,y in transverse if _frame_layer(self.ink[k])[1]==rails[i][1]
                                and max(dist(x,rails[i][-1]),dist(y,rails[3-i][-1]))<=.018*t
                                and max(abs(_dot(subtract(pt,stop),axis)) for pt in (x,y))<=EPS}
                               for i in (0,1)]
                    if all(len(q)==1 for q in witness):
                        terminal = stop
                        break
                    witness = [set(),set()]
            if not all(witness):
                # At an interleaved T both near rails stop at the same
                # station, while the far rails continue beyond the branch.
                for i,j in ((0,1),(3,2)):
                    at = rails[j][-1]
                    inset = dist(at,rails[i][-1])
                    if (not .075*t<inset<.22*t or abs(_dot(subtract(at,tip),axis)-inset)>1e-6*t
                            or abs(_dot(subtract(rails[i][-1],at),axis))>1e-6*t
                            or min(_dot(subtract(rails[3-k][-1],tip),axis) for k in (i,j))<.5*t):
                        continue
                    witness = [{k for k,x,y in transverse if _frame_layer(self.ink[k])[1]==role
                                and dist(x,y)>=t and dist((x if i==3 else y),mark)<=1e-6*t}
                               for role,mark in (("stud",at),("wall",_scaled(at,axis,-inset)))]
                    if all(len(q)==1 for q in witness):
                        terminal = _scaled(tip,axis,inset)
                        break
                    witness = [set(),set()]
            if not all(witness):
                for i,j in [(0,1),(3,2)]:
                    if not .05*t<=_dot(subtract(rails[j][-1],rails[i][-1]),axis)<=.23*t:
                        continue
                    witness = [{k for k,x,y in transverse if _frame_layer(self.ink[k])[1]==rails[h][1]
                                and dist((x if i==3 else y),rails[h][-1])<=.018*t} for h in (i,j)]
                    if all(witness):
                        break
                if not all(witness):
                    return False
            used.update(set.union(*witness)&set(proof))
            blind.append((tip,terminal))
        if signed:
            return signed==1 and not windows and used==set(proof)
        if not windows or len(hosts)!=1:
            return False
        original = self.observed[hosts.pop()]
        if any(min(dist(p,q) for q in pair(original))>.02*t for _,p in blind):
            return False
        blind = [tip for tip,_ in blind]
        used.update(self._overprints(key,original["sourceIds"]) or ())
        left = set(proof)-used
        if len(left)==1:
            tag = self.ink[next(iter(left))]
            pts = tag["shape"]
            if (not re.search(r"(?:^|[\W_])xref(?:$|[\W_])",tag.get("layer") or "",re.I)
                    or pts["kind"]!="polyline" or not pts.get("filled") or not pts["closed"]
                    or not 3<=len(pts["points"])<=8 or not .98*original["thickness"]<=t<original["thickness"]):
                return False
            corners = [subtract(point(p),a) for p in pts["points"]]
            n = _unit(a,b)
            ys = [cross(n,p) for p in corners]
            return (max(dist(x,y)for x in corners for y in corners)<=.025*original["thickness"]
                    and all(0<_dot(p,n)<dist(a,b) for p in corners)
                    and abs(max(min(ys),-max(ys))-t/2)<=EPS)
        if len(left)==2 and windows==1 and len(blind)==1:
            dim,line = sorted((self.ink[k] for k in left), key=lambda p:p["shape"]["kind"]=="line")
            shape = dim["shape"]
            if (re.search(r"(?:^|[\W_])dimensions$",dim.get("layer") or "",re.I)
                    and line.get("layer")==dim.get("layer") and line["shape"]["kind"]=="line"
                    and shape["kind"]=="polyline" and shape["closed"] and shape["filled"]):
                z = _unit(a,b)
                def local(q):
                    v = subtract(q,a)
                    return _dot(v,z),cross(z,v)
                xs,ys = zip(*(local(point(p)) for p in shape["points"]))
                dx,dy = max(xs)-min(xs),max(ys)-min(ys)
                x,y = (max(xs)+min(xs))/2,(max(ys)+min(ys))/2
                (u,l),(v,r) = map(local,pair(line["shape"]))
                side = 1 if y>0 else -1
                low,high = sorted(side*(q-y) for q in (l,r))
                return (len(self._physical_pens(key))==4 and 0<dist((dx,dy),(0,0))<.025*t
                        and abs(dx-dy)<1e-6*t and .32*t<=abs(y)<.43*t and t<x<dist(a,b)-t
                        and 0<u<dist(a,b) and u==v and .65*t<=abs(u-x)<t
                        and abs(abs(u-x)+low)<1e-6*t and high>4*t)
            for o in self.original.values():
                if o["evidence"]!="CappedLayeredSwing" or min(dist(blind[0],p) for p in pair(o))>.05*t:
                    continue
                axis = _unit((a if b==blind[0] else b),blind[0])
                stop = min(pair(o),key=lambda p:dist(p,blind[0]))
                for swing in o["swingObservations"]:
                    if (left=={swing["arcSourceId"],*swing["openLeafSourceIds"]}
                            and (dist(stop,blind[0])<=.0125*t or self._trimmed_hinge(key,axis,stop,blind[0],t,swing))
                            and dist(point(swing["hinge"]),blind[0])<.56*t
                            and self.layered_swing(o["id"])):
                        return True
        return not left or windows==1 and self._leader(left,a,b,t)


    def _core(self, owner, sid, probe, eps):
        if (sid not in self.observed[owner]["sourceIds"]
                or sid not in self.raw["finishVisibility"]["compositePaintIds"]):
            return None
        shape = self.ink[sid]["shape"]
        if shape["kind"]!="polyline" or not shape["filled"] or not 4<=len(shape["points"])<=10:
            return None
        pts = list(map(point,shape["points"]))
        if pts[0]==pts[-1]:
            pts.pop()
        # Convex, filled and visibly centered on this owner's structural core.
        a,b = pair(self.observed[owner])
        t = self.observed[owner]["thickness"]
        offsets = [cross(_unit(a,b),subtract(p,a)) for p in pts]
        if not min(offsets)<-.08*t<.08*t<max(offsets) or max(offsets)-min(offsets)>1.005*t:
            return None
        signs = [cross(_unit(u,v),subtract(probe,u)) for u,v in _segments(pts) if u!=v]
        return pts if signs and (min(signs)>=-eps or max(signs)<=eps) else None

    def gray_joint(self, links):
        """Require a split on the actual through axis and reciprocal full-face paint."""
        edge, = links
        a,b = (edge[k] for k in ENDS)
        end,hub = endpoints(self.nodes,edge)
        stem,host = owners = edge["materialWallIds"]
        ids = edge["sourceIds"]
        visibility = self.raw["finishVisibility"]
        if (not re.fullmatch(rf"p{self.raw['pageNumber']}:gray-through:[1-9]\d*",edge["connectionId"])
                or edge["connectionKind"]!="SourceBackedLiningContact" or edge["wallIds"]
                or edge["openingIds"] or edge.get("contributesWallMaterial") is not False
                or edge.get("addsWallMaterial") or stem==host or len(ids)!=2 or len(set(ids))!=2
                or visibility["status"]!="available" or set(ids)-set(visibility["neutralStripIds"])):
            return False
        for node,key,count in [(a,stem,1),(b,host,2)]:
            row = self.nodes[node]
            parts = [e for e in self.incident[node] if e["contributesWallMaterial"] is True
                     and e["wallIds"]==[key] and not e["openingIds"]]
            if (row["wallIds"]!=[key] or len(parts)!=count or row["degree"]!=count+1
                    or len(self.incident[node])!=count+1):
                return False
        tip = pair(self.observed[stem])
        run = pair(self.observed[host])
        t,h = [self.observed[k]["thickness"] for k in owners]
        axis = _unit(*run)
        d = _unit(end,hub)
        if (min(t,h)<=EPS or end not in tip or not subsegment([hub],run)
                or dist(_scaled(end,d,-1),_scaled(end,_unit(end,tip[1-tip.index(end)]),1))>EPS
                or min(dist(hub,p) for p in run)<=t/2 or abs(_dot(axis,d))>EPS
                or abs(dist(end,hub)-h/2)>EPS):
            return False
        lane = bar(end,hub,t)
        if any(_polygon_clip(*pair(o),list(lane),strict=False) for o in self.original.values()):
            return False
        for i,(key,sid) in enumerate(zip(owners,ids)):
            w,s,d0,b0 = self.walls[key],self.observed[key],self.decisions[key],self.barriers[key]
            if (not key.startswith("neutral-strip:") or d0["status"]!="Ready"
                    or d0["reason"]!="source_bounded_gray_strip" or d0.get("placementExtent")
                    or w["decision"]!=d0 or w["body"]!="FilledBody" or s["body"]!=w["body"]
                    or w.get("curve") or s.get("curve") or w["openingIntervals"]
                    or sid not in s["sourceIds"] or sid not in self.decisions[owners[1-i]]["supportSourceIds"]
                    or set(s["sourceIds"])-set(visibility["neutralStripIds"])
                    or w["sourceIds"]!=s["sourceIds"] or b0["sourceIds"]!=s["sourceIds"]
                    or w["thickness"]!=s["thickness"] or b0["thickness"]!=w["thickness"]
                    or len(w["spans"])!=1 or w["spans"]!=b0["spans"] or w["spans"][0].get("curve")
                    or pair(s)!=pair(w["centerLine"]) or pair(s)!=pair(b0["spans"][0])):
                return False
            src = self.ink[sid]
            shape = src["shape"]
            if (src.get("layer") or src.get("layerCategoryOverride") or shape["kind"]!="polyline"
                    or not shape["filled"] or not shape["closed"]):
                return False
            ring = list(map(point,shape["points"]))
            if ring[0]==ring[-1]:
                ring.pop()
            # A diagonal elsewhere in the same tile does not weaken the mating edge.
            inside = hub if i else _scaled(end,d,-t/2)
            if len(set(ring))!=4 or len(ring)!=4:
                return False
            sides = [cross(_unit(x,y),subtract(inside,x)) for x,y in _segments(ring)]
            if (min(sides)<-EPS and max(sides)>EPS or not any(
                    subsegment([_scaled(end,axis,-t/2),_scaled(end,axis,t/2)],face)
                    for face in _segments(ring))):
                return False
        return True

    def composite_joint(self, links):
        edge = links[0]
        ids,owners = edge["sourceIds"],edge["materialWallIds"]
        hub = edge["endNodeId"]
        center = point(self.nodes[hub]["position"])
        if (len(ids)!=2 or len(set(ids))!=2 or len(owners)!=2 or len(set(owners))!=2
                or not all(k.startswith("composite-stock:") for k in owners)
                or any(e["endNodeId"]!=hub or e["openingIds"] or e["wallIds"]
                       or e.get("contributesWallMaterial") is not False or e.get("addsWallMaterial")
                       or e["connectionKind"]!="SourceBackedLiningContact" or e["materialWallIds"]!=owners
                       or e["sourceIds"]!=ids for e in links)):
            return False
        left = self.tip(owners[0],edge["startNodeId"])
        if not left:
            return False
        p,d,t,_ = left
        other = self.observed[owners[1]]
        h = other["thickness"]
        eps = .002*max(t,h)
        if not subsegment([center],(p,_scaled(p,d,h))) or abs(dist(p,center)-h/2)>eps:
            return False
        if ":composite-joint:" in edge["connectionId"]:
            if (not re.fullmatch(rf"p{self.raw['pageNumber']}:composite-joint:[1-9]\d*",edge["connectionId"])
                    or len(links)!=2 or self.nodes[hub]["wallIds"] or self.nodes[hub]["degree"]!=2
                    or len(self.incident[hub])!=2 or abs(t-h)>.005*max(t,h)):
                return False
            right = self.tip(owners[1],links[1]["startNodeId"])
            if not right:
                return False
            q,f,_,_ = right
            a,b = [self._core(k,i,r,eps) for k,i,r in zip(owners,ids,(p,q))]
            if (not a or not b or self.ink[ids[0]].get("layer")!=self.ink[ids[1]].get("layer")
                    or abs(_dot(f,d))>EPS or dist(_scaled(q,f,t/2),center)>eps):
                return False
            # A corner needs the same diagonal in both individual core polygons.
            return any(dist(u,v)>=.36*t and .67<=abs(_dot(_unit(u,v),d))<.75
                       and abs(cross(_unit(u,v),subtract(center,u)))<=eps
                       and -eps<=_dot(subtract(center,u),_unit(u,v))<=dist(u,v)+eps
                       and max(dist(u,x),dist(v,y))<=eps
                       for u,v in _segments(a) for l,r in _segments(b) for x,y in ((l,r),(r,l)))
        # A through contact may only land on a split in an existing host.
        host = owners[1]
        halves = [e for e in self.incident[hub] if e["contributesWallMaterial"] and e["wallIds"]==[host]]
        return (len(links)==1 and len(halves)==2 and self.nodes[hub]["wallIds"]==[host]
                and subsegment([center],pair(other)) and abs(_dot(d,_unit(*pair(other))))<=EPS
                and min(dist(center,q) for q in pair(other))>=.48*t
                and self._core(owners[0],ids[0],_scaled(p,d,-.15*t),eps) is not None
                and self._core(host,ids[1],center,eps) is not None)


    def _signed_stop(self, o, arm):
        tip,d,t,key = arm
        if (o["kind"]!="Door" or o["operation"]!="Hinged" or len(o["hostWallIds"])!=2
                or len(o.get("swingObservations",()))!=1 or not 4*t<=dist(*pair(o))<=10*t):
            return None
        swing, = o["swingObservations"]
        proof = set(self.decisions[key]["supportSourceIds"])
        source = set(o["sourceIds"])
        arc_id = swing["arcSourceId"]
        leaf_id, = swing["openLeafSourceIds"]
        arc = self.ink[arc_id]["shape"]
        u,h,v = (point(swing[k]) for k in ("openTip","hinge","closedTip"))
        if (not {arc_id,leaf_id}<=proof&source or arc["kind"]!="arc" or point(arc["center"])!=h
                or point(o["hinge"])!=h or not 1.4<abs(arc["sweep"])<1.75
                or not 0<swing["leafTolerance"]<=.065*arc["radius"]
                or abs(arc["radius"]-dist(*pair(o)))>.1*t
                or min(max(dist(h,a),dist(v,b)) for a,b in (pair(o),pair(o)[::-1]))>.6*t
                or not any(min(max(dist(a,h),dist(b,u)),max(dist(b,h),dist(a,u)))<=swing["leafTolerance"]
                           for a,b in _frame_paths(self.ink[leaf_id]))):
            return None
        ends = [_scaled(h,(cos(a),sin(a)),arc["radius"]) for a in
                (arc["startAngle"],arc["startAngle"]+arc["sweep"])]
        if min(max(dist(a,u),dist(b,v)) for a,b in (ends,ends[::-1]))>EPS:
            return None
        rails = self.section(arm,(-d[1],d[0]))
        if not rails or not {rails[0][2],rails[-1][2]}<=source:
            return None
        used = {arc_id,leaf_id}
        for i in (0,1):
            matches = [k for k in proof if (i or k in source)
                       and _frame_layer(self.ink[k])==_frame_layer(self.ink[rails[i][2]])
                       and (self.ink[k].get("strokeWidth") or 0)>0
                       and any(max(abs(_dot(subtract(v,tip),d)) for v in (x,y))<1e-6
                               and max(dist(x,rails[i][-1]),dist(y,rails[3-i][-1]))<(1e-6 if i==0 else .018*t)
                               for a,b in _frame_paths(self.ink[k]) for x,y in ((a,b),(b,a)))]
            if len(matches)!=1:
                return None
            used.update(matches)
        return used


    def _jamb_cross(self, center, jamb, stem, ids):
        """Check all 16 turned rails and four closures. The other stubs add no material."""
        p,d,t,key = jamb
        q,f,h,_ = stem
        eps = t*.02
        x,y = (-d[0],-d[1]),(-f[0],-f[1])
        section = self.section(stem,x)
        corner = _scaled(_scaled(center,d,t/2),f,t/2)
        if (abs(t-h)>.01*t or abs(_dot(x,y))>EPS or not section
                or dist(_scaled(q,f,t/2),center)>.005*t or not self.clear(
                    bar(_scaled(center,x,-t/2),_scaled(center,x,t/2),t),
                    cap=(corner,_frame_layer(self.ink[section[0][2]]),t))):
            return False
        group = _frame_layer(self.ink[section[0][2]])[0]
        left = set(ids)
        def find(at,axis,role):
            candidates = [(k,b) for k in left if _frame_layer(self.ink[k])==(group,role)
                          for u,v in _frame_paths(self.ink[k]) for a,b in ((u,v),(v,u))
                          if dist(a,at)<=eps and _dot(_unit(a,b),axis)>.99998]
            if len(candidates)!=1:
                raise ValueError("uncorroborated stud return")
            k,b = candidates[0]
            left.remove(k)
            return k,b
        for sign in (-1,1):
            out = x[0]*sign,x[1]*sign
            ends = []
            for i,rail in enumerate(section):
                offset = _dot(subtract(rail[-1],center),x)
                width = abs(_dot(subtract(section[1 if sign<0 else 2][-1],center),x))
                pt = _scaled(_scaled(center,out,t/2 if rail[1]=="wall" else width),y,offset)
                k,end = find(pt,out,rail[1])
                branch,far = find(pt,y if i>=2 else f,rail[1])
                length = _dot(subtract(end,center),out)
                if (dist(far,pt)<3*t or not .74*t<=length<=2.01*t
                        or (i>=2 and branch not in self.observed[stem[-1]]["sourceIds"])
                        or (sign>0 and abs(length-dist(center,pair(self.observed[key])[0]))>eps)):
                    return False
                ends.append(end)
            for j,role in enumerate(("wall","stud")):
                k,pt = find(ends[j],y,role)
                if dist(pt,ends[3-j])>eps or not self.ink[k].get("strokeWidth"):
                    return False
        return not left


    def closure(self, key):
        """Every visible ply must tile the measured stock between the surveyed faces."""
        stock,decision = self.observed[key],self.decisions[key]
        w,body = self.walls[key],self.barriers[key]
        ids,t = stock["sourceIds"],stock["thickness"]
        a,b = pair(stock)
        length,axis = dist(a,b),_unit(a,b)
        eps = .002*t
        if (not re.fullmatch(rf"composite-stock:closure:{self.raw['pageNumber']}:[1-9]\d*",key)
                or decision["reason"]!="source_bounded_composite_stock" or decision["status"]!="Ready"
                or w["decision"]!=decision or body["sourceIds"]!=ids or w["sourceIds"]!=ids
                or body["thickness"]!=t or w["thickness"]!=t or len(w["spans"])!=1
                or t<=EPS or length<.4*t or ids!=sorted(set(ids)) or w["openingIntervals"]
                or body["spans"]!=w["spans"] or pair(body["spans"][0])!=(a,b)
                or not decision["supportSourceIds"] or set(decision["supportSourceIds"])-self.ink.keys()):
            return False
        courses,faces = defaultdict(list),defaultdict(list)
        for sid in ids:
            shape = self.ink[sid]["shape"]
            def uv(p):
                delta = subtract(p,a)
                return _dot(delta,axis),cross(axis,delta)
            if shape["kind"]=="line":
                (lo,u),(hi,v) = sorted(map(uv,pair(shape)))
                if abs(v-u)>eps or abs(abs(u)-.5*t)>eps:
                    return False
                faces[u>0].append((max(0.,lo),min(hi,length)))
                continue
            if (shape["kind"]!="polyline" or not shape["filled"]
                    or sid not in self.raw["finishVisibility"]["compositePaintIds"]):
                return False
            u,v = zip(*(uv(point(x)) for x in shape["points"]))
            low,high = min(v),max(v)
            corners = list(zip(u,v))
            sides = [[x for x,y in corners if abs(y-level)<=eps] for level in (low,high)]
            lo,hi = max(map(min,sides)),min(map(max,sides))
            turns = [cross(subtract(q,p),subtract(r,p)) for p,q in _segments(corners) for r in corners]
            if high-low<=4*eps or hi-lo<=eps or min(turns)<-EPS and max(turns)>EPS:
                return False
            k = next((k for k in courses if max(abs(low-k[0]),abs(high-k[1]))<=eps),(low,high))
            courses[k].append((max(0.,lo),min(length,hi)))
        if len(courses) not in (3,4) or len(faces)!=2 or sum(map(len,faces.values())) not in (2,3):
            return False
        level = -t/2
        for (lo,hi),pieces in sorted(courses.items()):
            if (abs(lo-level)>eps or abs(interval_union(pieces)-length)>len(pieces)*eps
                    or abs(sum(y-x for x,y in pieces)-length)>len(pieces)*eps):
                return False
            level = hi
        return (abs(level-t/2)<=eps and all(min(l for l,_ in r)<=eps and max(h for _,h in r)>=length-eps
                                            for r in faces.values()))

    def _leader(self, ids, a, b, t, *, hub=None, bay=False):
        if len(ids)!=2:
            return False
        arrow,shaft = sorted((self.ink[k] for k in ids),key=lambda p:not p["shape"].get("filled"))
        x,y = arrow["shape"],shaft["shape"]
        layer = r"(?:^|[\W_])notes?(?:$|[\W_])" if hub else r"(?:^|[\W_])(?:notes?|symbol)$"
        if (arrow.get("layer")!=shaft.get("layer") or not re.search(layer,
                arrow.get("layer") or "",re.I) or x["kind"]!="polyline" or not x.get("filled")
                or not x["closed"] or y["kind"]!="polyline" or y.get("filled") or y["closed"]
                or not (.05 if bay else .055 if hub else .065)*t<=shaft["strokeWidth"]<(.15 if bay else .14)*t):
            return False
        l,p,r = map(point,x["points"])
        line = list(map(point,y["points"]))
        if len(line)==4 and not hub and not bay:
            origin,elbow,split,end = line
            if not ((elbow[0]==split[0]==end[0] or elbow[1]==split[1]==end[1])
                    and _dot(subtract(split,elbow),subtract(end,split))>0):
                return False
        else:
            origin,elbow,end = line
        m = _scaled(l,subtract(r,l),.5)
        n = _unit(a,b)
        h = dist(p,m)
        if hub is not None:
            # Only a note in the unused outer quadrant can explain extra
            # paint at a corner. Neither leg may lie under its triangle.
            dx,dy = map(abs,subtract(a,b))
            def extent(q):
                return max(abs(q[0]-hub[0])/dx,abs(q[1]-hub[1])/dy)
            return (.7*t<=h<1.95*t and .27*h<=dist(l,r)<.39*h
                    and abs(_dot(_unit(l,r),_unit(p,m)))<=.02
                    and .8<=extent(p)<=1 and min(extent(l),extent(r))>=1.3
                    and all(_dot(subtract(z,hub),subtract(q,hub))<0 for q in (a,b) for z in (l,p,r))
                    and dist(m,origin)<.012*t and dist(origin,elbow)>2*h and dist(elbow,end)>.35*t
                    and _dot(_unit(elbow,origin),_unit(m,p))>.9999
                    and (elbow[0]==end[0] or elbow[1]==end[1])
                    and _dot(subtract(elbow,hub),subtract(end,elbow))>0)
        sign = 1 if cross(n,subtract(m,a))>0 else -1
        if bay:
            short = h<1.25*t
            if short and (min(sign*cross(n,subtract(q,a)) for q in (l,r))<=t
                          or not any(abs(cross(_unit(x,y),subtract(p,x)))<.012*t for _,_,_,x,y in bay)):
                return False
            return (.8*t<=h<2*t and .26*h<=dist(l,r)<.4*h
                    and abs(_dot(_unit(l,r),_unit(p,m)))<=.025
                    and all(.8*t<_dot(n,subtract(q,a))<dist(a,b)-.8*t for q in (l,p,r))
                    and min(sign*cross(n,subtract(q,a)) for q in (l,r))>=.6*t
                    and abs(cross(n,subtract(p,a)))<=.42*t and dist(m,origin)<.012*t
                    and _dot(_unit(elbow,origin),_unit(m,p))>.9998
                    and dist(origin,elbow)>(2*h if short else h) and dist(elbow,end)>.4*t
                    and min(sign*cross(n,subtract(q,a)) for q in (elbow,end))>t)
        short_landing = (dist(origin,elbow)>h and (elbow[0]==end[0] or elbow[1]==end[1])
                         and sign*cross(n,subtract(elbow,a))>t
                         and abs(cross(_unit(elbow,origin),_unit(elbow,end)))>.22)
        short_head = (.84*t<=h<1.05*t and .31*h<=dist(l,r)<.35*h
                      and abs(cross(n,subtract(p,a)))<.1*t and sign*cross(n,subtract(m,a))>.4*t
                      and dist(origin,elbow)>3*h and sign*cross(n,subtract(elbow,a))>2*t)
        return ((short_head or 1.3*t<=h<=1.95*t) and .27*h<=dist(l,r)<=.39*h
                and abs(_dot(_unit(l,r),_unit(p,m)))<=(.03 if short_head else .02)
                and .7*t<=_dot(n,subtract(p,a))<=dist(a,b)-.7*t and abs(cross(n,subtract(p,a)))<=.42*t
                and all(0<_dot(n,subtract(z,a))<dist(a,b) for z in (l,r))
                and min(sign*cross(n,subtract(z,a)) for z in (l,r))>=(.3 if short_head else .61)*t
                and dist(m,origin)<.012*t and (dist(origin,elbow)>2*h or short_landing)
                and dist(elbow,end)>.35*t and sign*cross(n,subtract(end,a))>t
                and _dot(_unit(elbow,origin),_unit(m,p))>.9999)


def _frame_receipts(page, raw, previous=None):
    joints, windows, proven, errors = defaultdict(list), [], {}, []
    for e in page["wallGraph"]["edges"]:
        cid = e.get("connectionId") or ""
        if (":framed-corner:" in cid or ":composite-joint:" in cid or ":composite-through:" in cid
                or ":gray-through:" in cid or (e.get("connectionKind")=="SourceBackedLiningContact"
                    and any(k.startswith("neutral-strip:") for k in e.get("materialWallIds",())))):
            joints[cid].append(e)
        if cid.startswith(("measured-frame:", "composite-portal:", "framed-portal:", "bypass-portal:")):
            windows.append(e)
    doors = {r["id"] for data in (page,raw or {}) for r in data.get("openings",())
             if r.get("evidence") == "CompositeJambSwing"}
    layered = {r["id"] for data in (page,raw or {}) for r in data.get("openings",())
               if r.get("evidence")=="CappedLayeredSwing" or r.get("id","").startswith("capped-layered:")}
    bypass = {r["id"] for data in (page,raw or {}) for r in data.get("openings",())
              if r.get("evidence")=="CappedBypassDoor" or r.get("id","").startswith("capped-bypass:")}
    piers = {w["wallId"] for w in page.get("walls", ()) if w["wallId"].startswith("frame-pier:")}
    turns = {w["wallId"] for w in page.get("walls", ()) if w["wallId"].startswith("frame-turn:")}
    closures = {w["wallId"] for w in page.get("walls", ()) if w["wallId"].startswith("composite-stock:closure:")}
    if not (joints or windows or doors or layered or bypass or piers or closures or turns):
        return {}, set(), []
    if not raw:
        return {}, set(), ["missing native framed contact evidence"]
    audit = _FrameAudit(page,raw)
    contacts = set()
    for key in sorted(bypass):
        try:
            if audit.bypass(key):
                continue
        except (KeyError,IndexError,TypeError,ValueError):
            pass
        errors.append(f"{key} unverified bypass door")
    for key in sorted(turns):
        try:
            if audit.turn_stock(key):
                continue
        except (KeyError,IndexError,TypeError,ValueError):
            pass
        errors.append(f"{key} unverified framed returns")
    for key in sorted(layered):
        try:
            if audit.layered_swing(key):
                continue
        except (KeyError,IndexError,TypeError,ValueError):
            pass
        errors.append(f"{key} unverified tagged door")
    for key in sorted(closures):
        try:
            if audit.closure(key):
                continue
        except (KeyError,IndexError,TypeError,ValueError):
            pass
        errors.append(f"{key} unverified composite plies")
    for key in sorted(piers):
        try:
            if audit.pier(key):
                continue
        except (KeyError, IndexError, TypeError, ValueError):
            pass
        errors.append(f"{key} unverified frame pier")
    for key in sorted(doors):
        try:
            hosted = bool(audit.rows[key]["placementHostWallIds"])
            if ((not hosted or any(e.get("connectionId") == "composite-portal:"+key for e in audit.portals[key]))
                    and audit.swing(key,hosted)):
                continue
        except (KeyError, IndexError, TypeError, ValueError):
            pass
        errors.append(f"{key} unverified composite jamb swing")
    for name, links in joints.items():
        try:
            if (audit.joint(links) if ":framed-corner:" in name else
                    audit.gray_joint(links) if ":gray-through:" in name else audit.composite_joint(links)):
                contacts.update(map(id,links))
                continue
        except (KeyError, IndexError, TypeError, ValueError):
            pass
        errors.append(f"{name} unverified framed contact")
    for edge in windows:
        try:
            composite = edge["connectionId"].startswith(("composite-portal:","framed-portal:"))
            if edge["connectionId"].startswith("bypass-portal:"):
                key, = edge["openingIds"]
                if key in bypass and audit.bypass(key):
                    proven[key] = edge
                    continue
                errors.append(f"{key} unverified bypass connection")
                continue
            if (audit.composite_portal(edge,previous) if composite else audit.window(edge,previous)):
                proven[edge["openingIds"][0]] = edge
                continue
        except (KeyError, IndexError, TypeError, ValueError):
            pass
        label = "composite portal" if composite else "measured window"
        errors.append(f"{edge['connectionId']} unverified {label}")
    return proven, contacts, errors


def _panel_level(wall, ink):
    """Read the signed level and verify that native lines actually close both ends."""
    shapes = [ink[k]["shape"] for k in wall["sourceIds"]]
    labels = [s["value"].strip() for s in shapes if s["kind"] == "text"]
    levels = [s for s in labels if re.fullmatch(r"[+-][0-9]+[.,][0-9]+", s)]
    if (len(levels) != 1 or not any(re.fullmatch(r"[A-Z]{1,5}-[0-9]{1,5}", s) for s in labels)
            or not any(s.lower() == "kg" for s in labels)
            or not any(s.isdecimal() and 0 < int(s) <= 100_000_000 for s in labels)):
        raise ValueError("unsigned panel")
    a, b = pair(wall)
    t, length, axis = wall["thickness"], dist(a, b), _unit(a, b)
    if not 0 < t < length or not isfinite(t):
        raise ValueError("panel gauge")
    caps = {0.: [], length: []}
    faces = set()
    for shape in shapes:
        if shape["kind"] != "line":
            continue
        p, q = (subtract(x, a) for x in pair(shape))
        u, v = sorted((_dot(axis, p), _dot(axis, q)))
        lo, hi = sorted((cross(axis, p)/t, cross(axis, q)/t))
        for tip, intervals in caps.items():
            if max(abs(u-tip), abs(v-tip)) <= .004*t and -.504 <= lo < hi <= .504:
                intervals.append((lo, hi))
        for face in (-.5, .5):
            if v-u >= .8*length and max(abs(lo-face), abs(hi-face)) <= .004:
                faces.add(face)
    for intervals in caps.values():
        cursor = -.5
        for lo, hi in sorted(intervals):
            if lo > cursor+.008:
                break
            cursor = max(cursor, hi)
        if cursor < .492 or len(faces) != 2:
            raise ValueError("unsupported panel face or end cap")
    level = float(levels[0].replace(",", "."))
    if not isfinite(level):
        raise ValueError("nonfinite elevation")
    return level


def _panel_seams(walls, levels):
    """Infer the repeated cap separation from source bodies independently of graph edges."""
    candidates, votes = [], Counter()
    for ka, a in walls.items():
        for kb, b in walls.items():
            if ka == kb or levels[ka] != levels[kb]:
                continue
            t = (a["thickness"] + b["thickness"])/2
            eps = .002*t
            if abs(a["thickness"]-b["thickness"]) > eps:
                continue
            # A straight uses two opposed tips. At an elbow a full through
            # body continues half the butt width beyond the axis crossing.
            for p, back in (pair(a), pair(a)[::-1]):
                u = _unit(back, p)
                for q, far in (pair(b), pair(b)[::-1]):
                    v, delta = _unit(q, far), subtract(q, p)
                    gap = _dot(delta, u)
                    if abs(cross(u, v)) <= 1e-6 and _dot(u, v) > 0 and abs(cross(u, delta)) <= eps:
                        if ka >= kb:
                            continue
                        contact, arms = q, 1
                    elif abs(_dot(u, v)) <= 1e-6:
                        overhang = -_dot(delta, v)
                        if abs(overhang-.5*a["thickness"]) > eps:
                            continue
                        contact, arms = _scaled(q, v, overhang), 2
                        gap -= .5*b["thickness"]
                    else:
                        continue
                    if eps < gap <= .10*t:
                        votes.update(((ka, p), (kb, q)))
                        center = _scaled(p, u, gap/2)
                        candidates.append((ka, kb, p, q, contact, center, arms, gap/t))

    def blocked(a, b, center):
        radius = .51*max(walls[k]["thickness"] for k in (a, b))
        for k, w in walls.items():
            if k in (a, b):
                continue
            p, q = pair(w)
            axis = _unit(p, q)
            delta = subtract(center, p)
            x = _dot(axis, delta)
            y = abs(cross(axis, delta))
            if dist((x, y), (min(max(x, 0.), dist(p, q)), min(y, w["thickness"]/2))) <= radius:
                return True
        return False

    clear = {(a, b): (p, contact, arms, ratio)
             for a, b, p, q, contact, center, arms, ratio in candidates
             if votes[a, p] == votes[b, q] == 1 and not blocked(a, b, center)}
    samples, accepted = defaultdict(list), {}
    for (a, _), (_, _, arms, g) in clear.items():
        if arms == 1:
            samples[levels[a]].append(g)
    for level, gaps in samples.items():
        gaps.sort()
        repeats = [g for lo, g, hi in zip(gaps, gaps[1:], gaps[2:]) if max(g-lo, hi-g) <= .05*g]
        if not repeats or max(repeats) > min(repeats)*1.05:
            continue
        nominal = (min(repeats)+max(repeats))/2
        for (a, b), (p, q, arms, gap) in clear.items():
            if levels[a] == level and abs(gap-nominal) <= .05*nominal:
                accepted[a, b] = (p, q, arms)
    return accepted


def _panel_joints(page, raw):
    """Audit only authored panel layouts, which cannot contain any apertures."""
    graph, exterior = page["wallGraph"], page["exteriorConnections"]
    tag = "source_supported_panel_seam_no_material"
    prior = (raw or {}).get("exteriorConnections") or {}
    if (not any(e.get("connectionKind") == "PanelJoint" for e in graph["edges"])
            and not any(e.get("kind") == "PanelJoint" or e.get("evidence") == tag
                        for g in (prior, exterior) for e in g.get("edges", ()))):
        return []
    if (not raw or prior != exterior
            or any(x.get(k) for x in (page, raw) for k in ("openings", "windowPanes", "objects", "objectGroups"))
            or any(e.get("openingIds") for g in (graph, exterior) for e in g["edges"])):
        return ["panel joint missing scan match or carrying an aperture"]
    if (exterior.get("boundaryCandidates") or page.get("exteriorEnclosures")
            or page.get("placementExteriorReconstruction", {}).get("boundaryCandidates")
            or page.get("placementRoomReconstruction", {}).get("rooms")):
        return ["panel joints cannot establish a room or building boundary"]
    try:
        ink = keyed(raw["primitives"], "id")
        walls, selected = keyed(raw["walls"], "id"), keyed(page["walls"], "wallId")
        decisions = keyed(raw["placementDecisions"], "wallId")
        barriers = keyed(page["barriers"], "wallId")
        levels = {}
        if not 6 <= len(walls) <= 128 or walls.keys() != barriers.keys():
            return ["panel joint owner inventory"]
        for k, w in walls.items():
            d, s, b = decisions[k], selected[k], barriers[k]
            if (not k.startswith("authored-precast-panel:") or d["status"] != "Ready"
                    or d["reason"] != "source_bounded_precast_panel" or s["decision"] != d
                    or s["openingIntervals"] or d["openingIds"] or d.get("placementExtent")
                    or w["body"] != "ParallelFaces"
                    or w.get("curve") or s.get("curve") or pair(s["centerLine"]) != pair(w)
                    or [pair(z) for z in b["spans"]] != [pair(w)]
                    or not b["thickness"] == w["thickness"] == s["thickness"]
                    or not d["supportSourceIds"] == s["sourceIds"] == w["sourceIds"] == b["sourceIds"]):
                return [f"{k} unverified panel joint owner"]
            levels[k] = _panel_level(w, ink)
        expected = _panel_seams(walls, levels)
        proofs = keyed([e for e in exterior["edges"] if e["kind"] == "PanelJoint"], "id")
        links = keyed([e for e in graph["edges"] if e.get("connectionKind") == "PanelJoint"
                       or e.get("connectionId") in proofs], "connectionId")
        if (not proofs or proofs.keys() != links.keys()
                or any(e["kind"] not in ("Wall", "PanelJoint") for e in exterior["edges"])):
            return ["panel joint projection inventory"]
        for g, rows, key in ((exterior, proofs, "wallIds"), (graph, links, "materialWallIds")):
            nodes = keyed(g["nodes"], "id")
            bodies, segments = defaultdict(Counter), defaultdict(list)
            for e in g["edges"]:
                if e.get("kind", e.get("connectionKind")) == "PanelJoint":
                    continue
                if len(e["wallIds"]) != 1 or e["contributesWallMaterial"] is not True:
                    return ["unsupported edge on panel layout"]
                segments[e["wallIds"][0]].append((endpoints(nodes, e), []))
                for end in ENDS:
                    bodies[e[end]].update(e["wallIds"])
            if (segments.keys() != walls.keys()
                    or any(check_axis(selected[k], barriers[k], v, {}) != "exact" for k, v in segments.items())):
                return ["physical panel extents changed at joint"]
            used = set()
            for name, row in rows.items():
                proof, link = proofs[name], links[name]
                a, b = row[key]
                if (a, b) not in expected:
                    a, b = b, a
                p, q, arms = expected[a, b]
                sources = sorted(set(walls[a]["sourceIds"] + walls[b]["sourceIds"]))
                if ((a, b) in used or proof["evidence"] != tag or link["connectionKind"] != "PanelJoint"
                        or link["materialWallIds"] != proof["wallIds"]
                        or proof["addsWallMaterial"] is not False or link.get("addsWallMaterial", False) is not False
                        or link["wallIds"] or row["contributesWallMaterial"] is not False
                        or row["openingIds"] or row["sourceIds"] != sources or row[key] != sorted((a, b))):
                    return [f"{name} unsupported panel joint"]
                used.add((a, b))
                i, j = (row[end] for end in ENDS)
                x, y = endpoints(nodes, row)
                if dist(x, q) < dist(x, p):
                    i, j, x, y = j, i, y, x
                if (dist(x, p) > EPS or dist(y, q) > EPS or bodies[i] != {a: 1} or bodies[j] != {b: arms}):
                    return [f"{name} displaced or detached panel joint"]
            if used != expected.keys():
                return ["incomplete panel joint coverage"]
    except (KeyError, TypeError, ValueError, ZeroDivisionError) as exc:
        return [f"invalid panel joint proof ({exc})"]
    return []


def selected_graph(page, *, measured=True, raw=None):
    """Return structural errors separately from per-wall geometric disagreement."""
    graph = page["wallGraph"]
    nodes = keyed(graph["nodes"], "id")
    apertures = keyed(page["openings"], "id")
    frames = {o["observation"]["id"]: o["frameOpeningId"] for o in page.get("windowPanes", ())}
    barriers = keyed(page["barriers"], "wallId")
    walls = keyed(page["walls"], "wallId")
    ready = set(page["wallSets"]["readyWallIds"])
    connections = keyed(page["exteriorConnections"]["edges"], "id")
    connection_nodes = keyed(page["exteriorConnections"]["nodes"], "id")
    corners = keyed(page.get("cornerJunctions", ()), "id")
    incidence, parts = defaultdict(set), defaultdict(list)
    degree, errors, tees, lining = Counter(), [], defaultdict(list), []
    errors.extend(_panel_joints(page, raw))
    paint = {}
    local_doors = short_swing_links(page, raw)
    framed,frame_errors = frame_axis_links(page,raw)
    errors.extend(frame_errors)
    windows, contacts, contact_errors = _frame_receipts(page, raw)
    errors.extend(contact_errors)
    framed_tees = set()
    pixels,pixel_errors=pixel_links(page,raw)
    errors.extend(pixel_errors)
    split_links = {id(e) for links in pocket_links(page, raw).values() for e in links}
    if (ready != set(barriers) or ready != {k for k, v in walls.items() if v["decision"]["status"] == "Ready"}
            or any(b["requiresReview"] for b in barriers.values())):
        errors.append("ready inventory")
    for i, edge in enumerate(graph["edges"]):
        owners, ids = edge["wallIds"], edge["openingIds"]
        segment = endpoints(nodes, edge)
        for end in ENDS:
            degree[edge[end]] += 1
            incidence[edge[end]].update(owners)
        if (dist(*segment) <= 0. or len(set(owners)) != len(owners) or len(set(ids)) != len(ids)
                or set(owners)-ready or set(ids)-apertures.keys()):
            errors.append(f"edge {i} incidence")
        if measured and edge.get("contributesWallMaterial") != bool(owners and not ids):
            errors.append(f"edge {i} material")
        if edge.get("connectionKind") == "SourceBackedPaintContact" and owners:
            errors.append(f"edge {i} paint contact cannot own material")
        if not owners:
            source = connections.get(edge.get("connectionId"))
            if source:
                portals = source["openingIds"] if source["kind"].endswith("Threshold") else []
                is_offset = edge["connectionKind"] == "NominalAxisContact" and source["kind"] == "Wall"
                if ids != portals or (edge["connectionKind"] != source["kind"] and not is_offset):
                    errors.append(f"edge {i} connection")
                elif edge["connectionKind"] == "NominalAxisContact":
                    id_list = edge["materialWallIds"]
                    if (len(id_list) != 1 or id_list != source["wallIds"]
                            or dist(*segment) > barriers[id_list[0]]["thickness"]*.15 + EPS
                            or min(dist(segment[1], p) for p in endpoints(connection_nodes, source)) > EPS):
                        errors.append(f"edge {i} unsupported nominal offset")
                elif portals and max(map(dist, segment, endpoints(connection_nodes, source))) > EPS:
                    errors.append(f"edge {i} shortened or displaced threshold")
                elif not subsegment(segment, endpoints(connection_nodes, source)):
                    errors.append(f"edge {i} misplaced connection")
            elif len(ids) == 1 and local_doors.get(ids[0]) is edge:
                continue
            elif len(ids) == 1 and framed.get(ids[0]) is edge:
                continue
            elif len(ids) == 1 and windows.get(ids[0]) is edge:
                continue
            elif id(edge) in contacts:
                if edge["connectionKind"] == "SourceBackedPartitionT":
                    framed_tees.add(edge["connectionId"])
                continue
            elif len(ids) == 1 and pixels.get(ids[0]) is edge:
                continue
            elif id(edge) in split_links:
                continue
            elif edge.get("connectionKind") == "PocketJambContact":
                errors.append(f"edge {i} unsupported split jamb")
            elif edge.get("connectionKind") == "SourceBackedPaintContact":
                name, members = edge.get("connectionId"), edge.get("materialWallIds", ())
                if (ids or not name or name in paint or not edge.get("sourceIds")
                        or len(members) != 2 or len(set(members)) != 2 or set(members)-ready
                        or edge.get("contributesWallMaterial") is not False):
                    errors.append(f"edge {i} unproven paint contact")
                else:
                    paint[name] = edge
            elif edge.get("connectionKind") == "SourceBackedLiningContact":
                if (ids or not edge.get("sourceIds") or not edge.get("connectionId")
                        or len(set(edge["materialWallIds"])) != 2 or set(edge["materialWallIds"])-ready):
                    errors.append(f"edge {i} unproven lining")
                lining.append(edge)
            elif edge.get("connectionKind") == "SourceBackedPartitionT":
                if (not edge.get("sourceIds") or not edge.get("connectionId") or ids
                        or not edge.get("materialWallIds") or set(edge["materialWallIds"])-ready):
                    errors.append(f"edge {i} unproven partition")
                else:
                    tees[edge["connectionId"]].append(edge)
            elif edge.get("junctionId") not in corners or ids:
                errors.append(f"edge {i} unsupported link")
        for owner in owners:
            parts[owner].append((segment, ids))
    for key, node in nodes.items():
        if (degree[key] != node["degree"] or not degree[key] or set(node["wallIds"])-ready
                or not incidence[key].issubset(node["wallIds"])):
            errors.append(f"node {key} incidence")
    portal_ends = [e[k] for e in graph["edges"] if e["openingIds"] for k in ENDS if degree[e[k]] < 2]
    if portal_ends:
        errors.append("dangling portal endpoints")
    physical = defaultdict(list)
    for edge in graph["edges"]:
        if edge["wallIds"] and not edge["openingIds"]:
            for i in (0, 1):
                physical[edge[ENDS[i]]].append(edge[ENDS[1-i]])
    for key, links in tees.items():
        # A measured seam may already span the two opposite arms. Both
        # neighboring terminals must have the declared wall incidence.
        central = links[0]["endNodeId"]
        owners = set(links[0]["materialWallIds"])
        arms = [e["materialWallIds"][0] for e in links]
        if len(arms) < 3:
            for near in physical[central]:
                arms.extend(owners & incidence[near])
        if (len(arms) != 3 or set(arms) != owners or len(owners) != 3
                or any(e["endNodeId"] != central or set(e["materialWallIds"]) != owners
                       or e["materialWallIds"][0] not in incidence[e["startNodeId"]] for e in links)):
            errors.append(f"{key} incomplete partition contact")
    splayed,outlined=defaultdict(list),defaultdict(list)
    sections = defaultdict(list)
    for link in lining:
        # An overprinted core can also be a host in the independent lining
        # pass. Only the original measured-section family is exclusive here.
        if (":section-" in (link.get("connectionId") or "")
                or any(w.startswith("measured-section:") for w in link.get("materialWallIds",()))):
            sections[link["connectionId"]].append(link)
            continue
        if ":outline-corner:" in (link.get("connectionId") or ""):
            outlined[link["connectionId"]].append(link)
            continue
        if ":splayed-return:" in (link.get("connectionId") or ""):
            splayed[link["connectionId"]].append(link)
            continue
        if any(owner not in incidence[link[end]] for owner, end in zip(link["materialWallIds"], ENDS)):
            errors.append(f"{link['connectionId']} unattached lining contact")
    if sections:
        ink = keyed((raw or {}).get("primitives", ()), "id")
        masks = list(_section_masks(ink))
        for key, links in sections.items():
            try:
                if raw and _section_link(links,nodes,walls,incidence,degree,ink,raw,masks):
                    continue
            except (KeyError, TypeError, ValueError, IndexError):
                pass
            errors.append(f"{key} unsupported measured section contact")
    for key,arms in splayed.items():
        if not _splayed_return(arms,nodes,walls,incidence,degree):
            errors.append(f"{key} unsupported splayed return")
    if outlined:
        ink=keyed((raw or {}).get("primitives",[]),"id")
        for key,arms in outlined.items():
            if not _outlined_joint(arms,nodes,walls,incidence,degree,ink):
                errors.append(f"{key} unsupported nested outline")
    if paint:
        if raw is None:
            errors.append("paint contacts require native source evidence")
        else:
            solid_owners = defaultdict(Counter)
            for edge in graph["edges"]:
                if edge["wallIds"] and not edge["openingIds"]:
                    for end in ENDS:
                        solid_owners[edge[end]].update(edge["wallIds"])
            ink = keyed(raw["primitives"], "id")
            observed = keyed(raw["walls"], "id")
            decisions = keyed(raw["placementDecisions"], "wallId")
            visible = set(raw.get("placementPaintIds") or ())
            remnants = {r["sourceId"]: r["outline"] for r in raw.get("placementPaintRemainders", ())
                        if not r.get("annotationMask")}
            for key, link in paint.items():
                a, b = (link[k] for k in ENDS)
                stem, host = link["materialWallIds"]
                if (degree[a] != 2 or solid_owners[a] != {stem: 1} or solid_owners[b][host] != 2
                        or not paint_evidence(link, nodes, walls, barriers, raw, ink, visible,
                                              remnants, observed, decisions)):
                    errors.append(f"{key} unproven paint contact")
    statuses = {key: check_axis(walls[key], b, parts.get(key, ()), frames) for key, b in barriers.items()}
    groups = component_sizes(incidence, graph["edges"])
    return dict(nodes=len(nodes), edges=len(graph["edges"]), ready=len(ready), partitionTs=len(tees)+len(framed_tees),
                liningContacts=len(lining)+len(contacts)-3*len(framed_tees),
                paintContacts=len(paint), degreeOne=sum(d == 1 for d in degree.values()),
                danglingPortalEnds=portal_ends,
                components=len(groups), largestComponentWalls=max(groups, default=0),
                singleWallComponents=groups.count(1), noWallComponents=groups.count(0),
                missing=sorted(ready-parts.keys()), axisStatus=dict(Counter(statuses.values())),
                mismatches={k: v for k, v in statuses.items() if v != "exact"}, errors=errors)


def measured_door(opening, prior, ink):
    """The jamb measurement can widen the original leaf. It cannot replace it."""
    proof = opening.get("physicalJambs") or {}
    revision = proof.get("revision")
    rails, caps = proof.get("railSourceIds", []), proof.get("capSourceIds", [])
    if (opening["kind"] != "Door" or opening.get("evidence") != "FiniteJambSwing"
            or revision not in (2, 3) or not proof.get("sourceLayer")
            or len(rails) != 2 or len(caps) < 2 or len(set(rails + caps)) != len(rails + caps)
            or not proof.get("hostWallId") or proof["hostWallId"] != opening.get("hostWallId")
            or any(prior.get(k) != opening.get(k) for k in
                   ("kind", "evidence", "hostWallId", "hostWallIds", "hinge",
                    "swingObservations", "sourceIds", "operation"))):
        return False
    if revision == 2:
        if proof != prior.get("physicalJambs") or pair(opening) != pair(prior):
            return False
    elif (proof.get("originalStart") != prior["start"] or proof.get("originalEnd") != prior["end"]
          or len(opening.get("hostWallIds", [])) not in (2, 3)
          or proof["hostWallId"] not in opening["hostWallIds"]
          or len(set(opening["hostWallIds"])) != len(opening["hostWallIds"])):
        return False
    a, b = pair(opening)
    if dist(a, b) <= EPS:
        return False
    axis = _unit(a, b)
    if revision == 3:
        left, right = [_dot(axis, subtract(p, a)) for p in pair(prior)]
        if not -EPS <= left < right <= dist(a, b) + EPS:
            return False
    if ink is None:
        return True
    lines = {}
    for key in rails + caps:
        p = ink.get(key, {})
        if p.get("layer") != proof["sourceLayer"] or p.get("shape", {}).get("kind") != "line":
            return False
        lines[key] = pair(p["shape"])
    ordered = [sorted(lines[k], key=lambda p: _dot(axis, subtract(p, a))) for k in rails]
    widths = []
    used_caps = set()
    for end, left, right in zip((a, b), *ordered, strict=True):
        width = dist(left, right)
        widths.append(width)
        tol = width * 1e-5
        if (width <= EPS or dist(end, tuple((x+y)/2 for x, y in zip(left, right))) > EPS
                or abs(_dot(axis, subtract(left, right))) > tol):
            return False
        parts = []
        for k in caps:
            if max(abs(_dot(axis, subtract(p, end))) for p in lines[k]) > tol:
                continue
            lo, hi = sorted(cross(axis, subtract(p, end)) for p in lines[k])
            if lo < -width/2-tol or hi > width/2+tol or hi-lo <= tol:
                return False
            parts.append((lo, hi))
            used_caps.add(k)
        if not parts:
            return False
        if revision == 3:
            # Grouped frames must close the entire casing depth on both
            # sides. A v2 cap only measures the rebate, not the whole face.
            cursor = -width/2
            for lo, hi in sorted(parts):
                if lo > cursor + tol:
                    return False
                cursor = max(cursor, hi)
            if cursor < width/2-tol:
                return False
    return used_caps == set(caps) and abs(widths[0]-widths[1]) <= min(widths)*1e-5


def raster_frame(opening, raw, ink):
    """Bind an active leaf and a wider physical threshold to one witnessed frame."""
    if (opening.get("evidence") != "RasterFiniteHingedDoor" or not raw or not ink
            or opening.get("operation") != "Hinged" or opening.get("kind") != "Door"
            or not opening.get("placementThreshold") or not opening.get("sourceIds")
            or len(opening.get("swingObservations", ())) != 1):
        return False
    source = raw.get("pdfInput") or {}
    recorded = [o for o in raw["openings"] if o["id"] == opening["id"]]
    if (len(recorded) != 1 or any(opening.get(k) != v for k, v in recorded[0].items())
            or any(i not in source.get("sourceImageIds", ()) or ink.get(i, {}).get("shape", {}).get("kind") != "image"
                   for i in opening["sourceIds"])):
        return False
    size = source["renderWidth"], source["renderHeight"]
    scale = raw["width"]/size[0], raw["height"]/size[1]
    swing = opening["swingObservations"][0]
    if swing.get("arcSourceId") not in opening["sourceIds"] or swing.get("hinge") != opening.get("hinge"):
        return False

    def matches(r):
        lo, hi = r["roughJambs"]
        a, b = r["activeJambs"]
        c, d = r["cross"]
        h, tip = r["leaf"]
        if not lo < a < b < hi or not c < d or bool(tip >= d) != r["opensHigh"] or c <= tip < d:
            return False
        def xy(s, t):
            return (t, s) if r["vertical"] else (s, t)

        def at(s, t):
            return tuple(q*z for q, z in zip(xy(s, t), scale))
        mid = (c+d)/2
        if (max(map(dist, (at(lo, mid), at(hi, mid)), pair(opening["placementThreshold"]))) > EPS
                or max(map(dist, (at(a, mid), at(b, mid)), pair(opening))) > EPS
                or dist(at(h+.5, tip+.5), point(swing["openTip"])) > EPS
                or abs(h-(b if r["hingeAtHigh"] else a)) > 1):
            return False
        patch = r["patch"]
        x, y, u, v = patch["bounds"]
        if (not 0 <= x < u <= size[0] or not 0 <= y < v <= size[1]
                or len(patch["luma"]) != (u-x)*(v-y) or len(patch["neutralInk"]) != len(patch["luma"])
                or not all(x <= i < u and y <= j < v for i, j in (xy(lo-1,c), xy(hi,d), xy(h,tip)))):
            return False
        # On both sides of a direct stock-to-stock threshold the active
        # jamb and stock end must have distinct jamb strokes in the patch.
        def ink_count(s):
            return sum(patch["neutralInk"][(j-y)*(u-x)+i-x] for i,j in (xy(s,t) for t in range(c,d)))
        return all(max(ink_count(s-1), ink_count(s)) > (d-c)/2 for s in (lo, a, b, hi))

    return sum(matches(r) for r in source.get("rasterFramedDoors", ())) == 1


def raster_window_receipt(receipt, info, ink, scale):
    """Reconstruct the clear span from the source strip and check the five-rail profile."""
    a, b = receipt["caps"]
    c, d = receipt["cross"]
    vertical = receipt["vertical"]
    depth, length = d-c, b-a
    if (not 22 <= depth <= 44 or not 36 <= length <= 210 or not 1.25*depth <= length <= 6*depth):
        return None

    def coord(along, across):
        return (across, along) if vertical else (along, across)

    patch = receipt["patch"]
    x, y, u, v = patch["bounds"]
    pixels, neutral = patch["luma"], patch["neutralInk"]
    if (type(vertical) is not bool or (x, y) != coord(a-9, c-4) or (u, v) != coord(b+10, d+4)
            or not 0 <= x < u <= info["renderWidth"] or not 0 <= y < v <= info["renderHeight"]
            or len(pixels) != (u-x)*(v-y) or len(neutral) != len(pixels)
            or any(type(val) is not int or not 0 <= val <= 255 for val in pixels)
            or any(type(val) is not bool for val in neutral)):
        return None
    sx, sy = scale
    images = []
    for key in info.get("sourceImageIds", ()):
        image = ink.get(key, {}).get("shape", {})
        if image.get("kind") != "image":
            continue
        ax, ay = point(image["min"])
        bx, by = point(image["max"])
        if max(ax, x*sx) < min(bx, u*sx) and max(ay, y*sy) < min(by, v*sy):
            images.append(key)
    if not images:
        return None

    def index(i, j):
        xx, yy = coord(i, j)
        return (yy-y)*(u-x) + xx-x

    for k, outward in ((a, -1), (b, 1)):
        jamb = [index(k, j) for j in range(c, d)]
        stock = [pixels[index(k+i*outward, j)] for j in range(c, d) for i in range(3, 9)]
        if (max(pixels[i] for i in jamb) > 154 or sum(pixels[i] for i in jamb) > 135*depth
                or 4*sum(neutral[i] for i in jamb) < depth
                or sum(pixels[index(k-outward, j)] for j in range(c, d)) < sum(pixels[i] for i in jamb)
                or sum(pixels[index(k-4*outward, j)] for j in range(c, d)) < 195*depth
                or sum(pixels[index(k-4*outward,c+i*depth//9)] for i in range(1,9)) < 184*8
                or 5*sum(v < info["threshold"] for v in stock) < len(stock)):
            return None
    pad = max(7, depth//3)
    profile = [sum(pixels[index(i, j)] for i in range(a+pad, b-pad))//(length-2*pad)
               for j in range(c-4, d+4)]
    lines = []
    for i in range(2, len(profile)-2):
        if not (profile[i] <= 221 and profile[i-1] > profile[i] <= profile[i+1]):
            continue
        # Thick rails can fall between two samples of the render grid.
        if profile[i] > min(profile[i-2],profile[i+2]):
            continue
        left = max(profile[max(0,i-3):i-1])
        right = max(profile[i+2:i+4])
        if min(left,right) >= profile[i]+18:
            lines.append(i)
    if len(lines) != 5 or lines[0] > 6 or lines[-1] < depth+1:
        return None
    indices = [i + .5*(profile[i] == profile[i+1]) for i in lines[1:4]]
    gaps = [j-i for i, j in zip(indices, indices[1:])]
    if (min(lines[1]-lines[0], lines[-1]-lines[-2]) < depth*.2 or abs(gaps[0]-gaps[1]) > 2
            or any(not .10*depth <= t <= .24*depth for t in gaps)
            or any(max(profile[i+1:j]) < max(205,max(profile[i],profile[j])+24)
                   for i, j in zip(lines, lines[1:]))):
        return None
    for rail in lines:
        y0 = rail+c-4
        for part in range(3):
            start = a+pad+part*(length-2*pad)//3
            stop = a+pad+(part+1)*(length-2*pad)//3
            dark = sum(min(pixels[index(i, j)] for j in range(y0-1,y0+2)) < 224 for i in range(start,stop))
            if 4*dark < 3*(stop-start):
                return None
    def reveal(k, step):
        return next(k+i*step for i in range(1,5)
                    if sum(pixels[index(k+i*step, j)] for j in range(c, d)) >= 195*depth)
    limits = max(a+2, reveal(a, 1)), min(b-2, reveal(b, -1)+1)
    tips = tuple((px*sx, py*sy) for px, py in (coord(t, (c+d)/2) for t in limits))
    return tips, sorted(images), depth*(sx if vertical else sy)


def _glazing_pane(rows, solid, n, w):
    """Locate the visible pane again on transposed, ink-filtered source samples."""
    if solid:
        profile=[]
        for row in rows:
            body=row[10:10+w]
            if sum(t<135 for t in body[3*w//10:7*w//10])*12<w:
                return None
            profile.append(sum(t<135 for t in body)*1000//w)
        thin=[i for i,v in enumerate(profile[10:-10]) if v<275]
        if (not thin or thin[-1]-thin[0]+1!=len(thin)
                or len(thin)*5<n*3 or len(thin)*4<3*w):
            return None
        common=sum(20*sum(rows[t+10][j+10]<135 for t in thin)>=19*len(thin)
                   for j in range(w//4,3*w//4))
        if common*16<w:
            return None
        for side in (profile[:10+thin[0]],profile[11+thin[-1]:]):
            if (len(side)>10+w//2 or max(side)<700
                    or sum(275<=t<=805 for t in side)*20<w):
                return None
        return [thin[0],n-1-thin[-1]]
    span=rows[10:-10]
    center=span[n//5:n-n//5]
    means=[sum(col)//len(col) for col in zip(*center)]
    faded=max(means)<190
    threshold=max(means)-(14 if faded else 80)
    peaks=[]
    start=None
    for j,v in enumerate(means[1:],1):
        if v<threshold:
            if start is None:
                start=j
        elif start is not None:
            if j-start<=max(6,w//3):
                peaks.append(min(range(start,j),key=means.__getitem__))
            start=None
    if not 3<=len(peaks)<=5:
        return None
    a,b=peaks[0],peaks[-1]
    if (b-a)*5<4*w or (b-a)*3>5*w or abs(a+b-w-20)>w:
        return None
    width=b-a+1
    dark=[sum(row[a:b+1])//width for row in span]
    limit=min(w,n//4)
    l=min(range(limit),key=dark.__getitem__)
    r=min(range(n-limit,n),key=dark.__getitem__)
    if (max(dark[l],dark[r])+(20 if faded else 55)>sum(means[a:b+1])//width
            or any(10*sum(t<threshold for t in span[i][a:b+1])<9*width for i in (l,r))):
        return None
    for j in peaks:
        hits=[i for i in range(l,r+1) if min(span[i][j-1:j+2])<threshold]
        if (len(hits)*5<4*(r-l+1)
                or max(y-x-1 for x,y in zip([l-1]+hits,hits+[r+1]))>max(3,w//2)):
            return None
    return [l,n-r]


def _glazing_receipt(rec, info, ink, scale):
    solid=rec["solid"]
    strips=info.get("rasterSolidStrips" if solid else "rasterFaintStrips",[])
    ids=[rec["before"],rec["after"]]
    if type(solid) is not bool or any(type(i) is not int or not 0<=i<len(strips) for i in ids):
        return None
    l,r=[strips[i] for i in ids]
    vert=l["vertical"]
    if type(vert) is not bool or r["vertical"]!=vert:
        return None
    def coord(t,j):
        return (j,t) if vert else (t,j)
    def tip(s,t):
        x,y=s["along"]
        a,b=s["cross"]
        return (a+b+(not solid))/2+(t-(x+y)/2)*s.get("slope",0)/4096,b-a
    a,b=l["along"][1],r["along"][0]
    (c,d),(f,g)=tip(l,a),tip(r,b)
    n,w=b-a,(d+g+1)//2
    if (not 11<=w<=128 or not w<=n<=480 or abs(d-g)*5>w or abs(c-f)*4>w
            or (solid and (w<32 or n>5*w)) or (not solid and not 3*w<=n<=9*w)):
        return None
    pos=int((c+f-w-(not solid)+1)/2)
    patch=rec["patch"]
    x,y,u,v=patch["bounds"]
    pixels,neutral=patch["luma"],patch["neutralInk"]
    if (any(type(z) is not int for z in [x,y,u,v,*rec["paneInset"]])
            or (x,y)!=coord(a-10,pos-10) or (u,v)!=coord(b+10,pos+w+11)
            or not 0<=x<u<=info["renderWidth"] or not 0<=y<v<=info["renderHeight"]
            or len(pixels)!=(u-x)*(v-y) or len(neutral)!=len(pixels)
            or any(type(p) is not int or not 0<=p<=255 or type(h) is not bool or h and p>=174
                   for p,h in zip(pixels,neutral))):
        return None
    # Shared shoulders must reproduce the independent host pixels exactly.
    for strip in (l,r):
        q=strip["patch"]
        i,j,k,m=q["bounds"]
        lo,hi=max(x,i),min(u,k)
        if lo>=hi or max(y,j)>=min(v,m):
            return None
        for yy in range(max(y,j),min(v,m)):
            o=(yy-y)*(u-x)+lo-x
            z=(yy-j)*(k-i)+lo-i
            if any(q[t][z:z+hi-lo]!=patch[t][o:o+hi-lo] for t in ("luma","neutralInk")):
                return None
    data=[p if not solid or h or p>=174 else 255 for p,h in zip(pixels,neutral)]
    rows=[data[i:i+u-x] for i in range(0,len(data),u-x)]
    if _glazing_pane(rows if vert else list(zip(*rows)),solid,n,w)!=rec["paneInset"]:
        return None
    sx,sy=scale
    images=[]
    for key in info.get("sourceImageIds",[]):
        t=ink.get(key,{}).get("shape",{})
        if t.get("kind")=="image":
            px,py=point(t["min"])
            qx,qy=point(t["max"])
            if px<u*sx and py<v*sy and qx>x*sx and qy>y*sy:
                images.append(key)
    if not images:
        return None
    return (tuple((xx*sx,yy*sy) for xx,yy in (coord(a,c),coord(b,f))),
            w*(sx if vert else sy),sorted(images))


def pixel_links(page,raw):
    """Check pixel glazing at two true wall endpoints, including nonmaterial incidence."""
    rows=[r for r in page["openings"] if r["id"].startswith("pixel-glazing:")]
    info=(raw or {}).get("pdfInput") or {}
    records=info.get("rasterGlazing",[])
    originals={r["id"]:r for r in (raw or {}).get("openings",[]) if r.get("id","").startswith("pixel-glazing:")}
    if not (rows or originals or records):
        return {},[]
    if (not records or len(records)>32 or info.get("route")!="raster" or info.get("threshold")!=174
            or not all(256<=info.get(k,0)<=32768 for k in ("renderWidth","renderHeight"))
            or [r["id"] for r in rows]!=list(originals)):
        return {},["pixel glazing inventory"]
    scale=raw["width"]/info["renderWidth"],raw["height"]/info["renderHeight"]
    ink=keyed(raw["primitives"],"id")
    measures=[_glazing_receipt(r,info,ink,scale) for r in records]
    if None in measures:
        return {},["invalid glazing frame pixels"]
    graph=page["wallGraph"]
    nodes=keyed(graph["nodes"],"id")
    barriers=keyed(page["barriers"],"wallId")
    solids,_=placed_material(page)
    errors,links,seen=[],{},[]
    for row in rows:
        key=row["id"]
        hosts=row["placementHostWallIds"]
        portal=[e for e in graph["edges"] if key in e["openingIds"]]
        matches=[w for ends,w,images in measures if images==row["sourceIds"]
                 and max(map(dist,ends,pair(row)))<=EPS]
        if (len(matches)!=1 or len(portal)!=1 or row["kind"]!="Window" or row.get("operation")!="Unknown"
                or row["evidence"]!="RasterWindowFrame" or not row.get("requiresReview")
                or row.get("hinge") or row.get("swingObservations") or row.get("placementThreshold")
                or len(hosts)!=2 or len(set(hosts))!=2 or set(hosts)-barriers.keys()
                or row.get("hostWallIds")!=hosts or row.get("hostWallId")!=hosts[0]
                or any(row.get(k)!=v for k,v in originals[key].items())):
            errors.append(f"{key} unsupported pixel frame")
            continue
        e=portal[0]
        pane=bar(*pair(row),max(barriers[h]["thickness"] for h in hosts))
        other=[(w,p) for w,p in solids if w not in hosts]+seen
        if (coverage(pane,other)["unionArea"]>EPS or e["openingIds"]!=[key] or e["wallIds"]
                or e.get("contributesWallMaterial") is not False or e.get("materialWallIds")!=hosts
                or e.get("connectionKind")!="WindowThreshold" or e.get("connectionId")!="pixel-glazing:"+key
                or endpoints(nodes,e)!=pair(row)):
            errors.append(f"{key} unsupported pixel threshold")
            continue
        for i,host in enumerate(hosts):
            body=barriers[host]
            if (not host.startswith("pixel-profile:") or abs(body["thickness"]-matches[0])>=matches[0]*.2
                    or not any(pair(s)[1-i]==pair(row)[i] and not s.get("curve")
                       and _dot(_unit(*pair(s)),_unit(*pair(row)))>.995 for s in body["spans"])
                    or not any(t["wallIds"]==[host] and not t["openingIds"] and t["contributesWallMaterial"]
                       and e[ENDS[i]] in (t[ENDS[0]],t[ENDS[1]]) for t in graph["edges"])):
                errors.append(f"{key} unsupported pixel pier")
                break
        else:
            seen.append((key,pane))
            links[key]=e
    return links,errors


def raster_windows(page, raw, ink, solids, portals):
    """A verified frame is a review observation only. Check its full physical keepout."""
    windows = [o for o in page["openings"] if o.get("evidence") == "RasterWindowFrame"
               and not o["id"].startswith("pixel-glazing:")]
    if not raw:
        return ["raster windows lack source"] if windows else []
    info = raw.get("pdfInput") or {}
    records = info.get("rasterWindowFrames", [])
    originals = {o["id"]:o for o in raw.get("openings", []) if o.get("evidence") == "RasterWindowFrame"
                 and not o["id"].startswith("pixel-glazing:")}
    if not (windows or records or originals):
        return []
    if (not records or len(records) > 32 or info.get("threshold") != 174
            or {o["id"] for o in windows} != originals.keys()
            or not all(0 < info.get(k, 0) <= 32768 for k in ("renderWidth", "renderHeight"))):
        return ["raster window inventory"]
    scale = (raw["width"]/info["renderWidth"], raw["height"]/info["renderHeight"])
    if any(type(t) is not int for r in records for t in (*r["caps"], *r["cross"], *r["patch"]["bounds"])):
        return ["invalid raster window coordinates"]
    rectangles = []
    for row in records:
        (a,b),(c,d) = row["caps"],row["cross"]
        x,y,u,v = (c,a,d,b) if row["vertical"] else (a,c,b,d)
        if any(max(x,l)<min(u,r) and max(y,t)<min(v,f) for l,t,r,f in rectangles):
            return ["overlapping raster window receipts"]
        rectangles.append((x,y,u,v))
    frames = [raster_window_receipt(r, info, ink, scale) for r in records]
    if any(f is None for f in frames):
        return ["invalid raster window evidence"]
    seen = []
    errors = []
    for row in windows:
        key = row["id"]
        if (row.get("kind") != "Window" or row.get("operation") != "Unknown"
                or not row.get("requiresReview") or row.get("hinge") or row.get("swingObservations")
                or row.get("placementThreshold") or row.get("placementHostWallIds")
                or row.get("hostWallId") or row.get("hostWallIds") or key in portals
                or any(row.get(k) != v for k, v in originals[key].items())):
            errors.append(f"{key} altered or hosted raster window")
            continue
        matching = [(pts, width) for pts, ids, width in frames
                    if ids == row.get("sourceIds") and max(map(dist, pts, pair(row))) <= EPS]
        if len(matching) != 1:
            errors.append(f"{key} missing or ambiguous frame evidence")
            continue
        pts, width = matching[0]
        pane = bar(*pts, width)
        if coverage(pane, solids+seen)["unionArea"] > EPS:
            errors.append(f"{key} blocked or duplicated window")
        seen.append((key, pane))
    return errors


def _symbol_witness(row, receipt, ink, info, scale):
    """Resample the native patch. Neither a wall ID nor an image alone proves a symbol."""
    door = row["kind"]=="Door"
    seed = receipt["seed"] if door else receipt
    vertical = seed["vertical"]
    def coord(a,b):
        return (b,a) if vertical else (a,b)
    def xy(a,b):
        p,q = coord(a,b)
        return p*scale[0],q*scale[1]
    # Match the two projected jambs before decoding a candidate mask.
    # This keeps the pixel work linear in the retained evidence.
    if door:
        tips = [xy((p+q)//2,sum(seed["cross"])/2) for p,q in zip(*seed["cuts"])]
    else:
        tips = [xy(p+.5,seed["casing"]+.5+seed["inward"]*seed["depth"]/2) for p in seed["jambs"]]
    if len(tips)!=2 or max(map(dist,tips,pair(row)))>EPS:
        return None
    patch = receipt["patch"]
    bounds = patch["bounds"]
    x,y,u,v = bounds
    luma,mask = patch["luma"],patch["neutralInk"]
    image, = info["sourceImageIds"]
    img = ink[image]["shape"]
    if (any(type(i)!=int for i in bounds) or type(vertical)!=bool
            or not 0<=x<u<=info["renderWidth"] or not 0<=y<v<=info["renderHeight"]
            or len(mask)!=(u-x)*(v-y) or len(luma)!=len(mask)
            or any(type(p)!=int or type(m)!=bool or not 0<=p<=255 or (m and p>=174)
                   for p,m in zip(luma,mask)) or img["kind"]!="image"
            or any(a>b*c+EPS for a,b,c in zip(point(img["min"]),(x,y),scale))
            or any(a<b*c-EPS for a,b,c in zip(point(img["max"]),(u,v),scale))):
        return None
    def marked(a,b):
        i,j = coord(int(a+.5),int(b+.5))
        return x<=i<u and y<=j<v and mask[(j-y)*(u-x)+(i-x)]
    def density(a,b,c,d):
        return 100*sum(marked(i,j) for i in range(a,b) for j in range(c,d))//((b-a)*(d-c))
    face = row["sourceIds"][1] if door else seed["faceId"]
    shape = ink[face]["shape"]
    if (not face.startswith("raster:face:") or face not in info["rasterSourceIds"] or shape["kind"]!="line"
            or row["sourceIds"]!=([image,face] if door else [image])):
        return None
    (fa,fc),(fb,fd) = [coord(p/scale[0],q/scale[1]) for p,q in pair(shape)]
    if fc!=fd:
        return None
    if not door:
        c,m,h,d = (seed[k] for k in ("casing","center","depth","inward"))
        a,b = seed["jambs"]
        # A reflected pixel index is one less than the reflected boundary.
        # Directed bands retain their original order after page rotation.
        cross_axis = 0 if vertical else 1
        directions = {p[cross_axis] > q[cross_axis]
                      for p,q in map(pair,info.get("bands", []))
                      if p[1-cross_axis] == q[1-cross_axis] and p != q}
        column = ceil(fc-1e-7)-1 if directions == {True} else int(fc+1e-7)
        if (any(type(i)!=int for i in (c,m,h,d,a,b)) or d not in (-1,1) or c!=column
                or not 54<=fb-fa<=310 or not int(fa+.5)+5<=m<=int(fb+.5)-5
                or (*coord(m-142,c-(10 if d>0 else 37)),*coord(m+143,c+(38 if d>0 else 11)))!=tuple(bounds)
                or not 17<=h<=34 or not m-110<=a<m<b<=m+110
                or abs(m*2-a-b)>h//3 or not 3*h<=b-a<=8*h
                or row.get("hinge") or row.get("swingObservations")):
            return None
        # Separate the registration mark from the rails and two independent jambs.
        mark = lambda dx: sum(marked(m+dx,c-d*j) for j in range(2,11))
        def cap(i):
            return sum(marked(i,c+d*j) for j in range(h+1))*100 >= 85*(h+1)
        def inner_jamb(i):
            return (cap(i) or (sum(marked(i,c+d*j) for j in range(h+1))*100 >= 75*(h+1)
                               and sum(marked(i,c+d*j) for j in range(5,h+1))*100 >= 85*(h-4)))
        def levels(lo,hi):
            return [density(lo,hi,c+d*j,c+d*j+1) for j in range(h+1)]
        inside = levels(a+7,b-7)
        if (mark(0)<7 or max(mark(-6),mark(6))>1 or not cap(a) or not cap(b)
                or any(inner_jamb(i) for i in range(a+7,b-7) if abs(m-i)>5)
                or inside[0]<80 or inside[-1]<83 or max(inside[h//3:2*h//3+1])<90
                or min(inside[2:h//3+1])>=16 or min(inside[2*h//3:h])>=32):
            return None
        for p in [levels(a-32,a-8),levels(b+8,b+32)]:
            if (p[0]>=75 or sum(p)<35*(h+1) or max(p[2:h//3+1])<82 or max(p[2*h//3:])<82
                    or sum(y>=24 for y in p[h//3:2*h//3+1])<h//5):
                return None
    else:
        c,e = seed["cross"]
        (l,r),(s,t) = seed["cuts"]
        a,b = (l+s)//2,(r+t)//2
        h = e-c
        if (any(type(i)!=int for i in (c,e,l,r,s,t)) or not 12<=h<=26
                or not 65<=min(r-l,t-s)<=max(r-l,t-s)<=150 or max(abs(l-s),abs(r-t))>12
                or any(type(seed[k])!=bool for k in ("quarter","reversed","positive"))
                or (b-a)*10<h*33 or fb-fa<29.5
                or not any(abs(fc-k)<=6.1 and min(abs(fb-i),abs(fa-j))<=7.1
                           for i,j,k in ((l,r,c),(s,t,e)))):
            return None
        extent = (b-a if seed["quarter"] else (b-a)*3//4)+11
        if (*coord(min(l,s)-23,c-(1 if seed["positive"] else extent)),
            *coord(max(r,t)+23,e+(extent if seed["positive"] else 2)))!=tuple(bounds):
            return None
        for i,j,k in [(l,r,c),(s,t,e)]:
            if (marked(i,k) or marked(j-1,k) or density(i,j,k,k+1)>=42
                    or not all(marked(v,k) for v in (*range(i-23,i),*range(j,j+23)))):
                return None
        if (min(density(a-21,a-6,c,e+1),density(b+6,b+21,c,e+1))<42
                or density(a+7,b-7,c,e+1)>44):
            return None
        sign = 1 if seed["positive"] else -1
        d = -1 if seed["reversed"] else 1
        pivot = a if d>0 else b
        quarter = seed["quarter"]
        radius = b-a-(2 if quarter else 0)
        offset = (e if sign>0 else c)-(4*sign if quarter else 0)
        angle = 1.5707963267948966 if quarter else .5235987755982988
        def radial(r,theta,j=0):
            return (pivot+d*r*cos(theta)+j*sin(theta),offset+sign*r*sin(theta)-j*sign*d*cos(theta))
        hinge = xy(pivot,offset)
        swing, = row["swingObservations"]
        if (point(row["hinge"])!=point(swing["hinge"]) or dist(hinge,point(row["hinge"]))>EPS
                or swing["arcSourceId"]!=image or swing["openLeafSourceIds"]!=[image]
                or swing.get("closedLeafSourceIds") or swing.get("segmentSourceIds")
                or abs(swing["leafTolerance"]-max(scale)*3)>EPS
                or dist(point(swing["openTip"]),xy(*radial(radius,angle)))>EPS
                or dist(point(swing["closedTip"]),xy(*radial(radius,0)))>EPS):
            return None
        angles = [.112+((1.48 if quarter else .70)-.112)*i/23 for i in range(24)]
        # A short straight furniture edge can also pass the radial tolerance.
        # Compare the observed mid-arc to the chord through the end clusters.
        if not quarter:
            radii = []
            for span in (angles[:3],angles[10:14],angles[-3:]):
                values = []
                for theta in span:
                    samples = [radius+j for j in range(-5,6) if marked(*radial(radius+j,theta))]
                    if samples:
                        values.append(sum(samples)/len(samples))
                if len(values)<2:
                    return None
                radii.append(median(values))
            if radii[1]-(radii[0]+radii[2])*.5*cos((.70-.112)*10.5/23)<1.3:
                return None
        if (sum(any(marked(*radial(radius*(.10+.85*i/19),angle,j)) for j in range(-3,4))
                for i in range(20))<18
                or sum(any(marked(*radial(radius+j,t)) for j in range(-3,4)) for t in angles)<21
                or sum(marked(*radial(radius+j,t)) for j in (-9,9) for t in angles)>17):
            return None
    return bar(*tips,h*scale[0 if vertical else 1])


def raster_symbols(page, raw, ink, solids, portals):
    """Candidates may be withheld on conflict. Every published opening needs one unique witness."""
    errors = []
    info = (raw or {}).get("pdfInput") or {}
    seen = []
    for evidence,prefix,field,kind,op,limit in [
            ("RasterPixelSwing","pixel-swing:","pixelSwings","Door","Hinged",10),
            ("RasterCasedWindow","pixel-cased-window:","rasterCasedWindows","Window","Unknown",24)]:
        def inventory(data):
            return [r for r in data.get("openings",()) if r["id"].startswith(prefix) or r.get("evidence")==evidence]
        rows = inventory(page)
        records = info.get(field,[])
        originals = inventory(raw or {})
        if not (rows or originals):
            continue
        if (not 0<len(rows)==len(originals)<=len(records)<=limit or info.get("threshold")!=174
                or info.get("analysisRevision")!=1 or info.get("route")!="raster"
                or not all(0<info.get(k,0)<=32768 for k in ("renderWidth","renderHeight"))):
            errors.append(f"{evidence} source inventory")
            continue
        scale = raw["width"]/info["renderWidth"],raw["height"]/info["renderHeight"]
        used = set()
        for i,(row,native) in enumerate(zip(rows,originals),1):
            key = row["id"]
            if (row!={**native,"placementHostWallIds":[]} or key!=f"{prefix}{raw['pageNumber']}:{i}"
                    or row.get("evidence")!=evidence or row["kind"]!=kind or row["operation"]!=op
                    or not row["requiresReview"] or row.get("placementThreshold") or row.get("hostWallId")
                    or row.get("hostWallIds") or row.get("physicalJambs") or key in portals
                    or any(key in e["openingIds"] for e in page["wallGraph"]["edges"])):
                errors.append(f"{key} altered or hosted review symbol")
                continue
            try:
                matches = [(j,body) for j,r in enumerate(records)
                           if (body:=_symbol_witness(row,r,ink,info,scale)) is not None]
            except (KeyError,IndexError,TypeError,ValueError,ZeroDivisionError):
                matches = []
            if len(matches)!=1 or matches[0][0] in used:
                errors.append(f"{key} unverified source pixels")
                continue
            j,body = matches[0]
            used.add(j)
            if (coverage(body,solids+seen)["unionArea"]>EPS
                    or any(_polygon_clip(*pair(o),list(body),strict=True) for o in page["openings"] if o["id"]!=key)):
                errors.append(f"{key} obstructed or duplicated review symbol")
            seen.append((key,body))
    return errors


def _paired_require(ok, message):
    if not ok:
        raise ValueError(message)


def _paired_local(a, b):
    axis = _unit(a, b)
    return lambda p: (_dot(subtract(p, a), axis), cross(axis, subtract(p, a)))


def _paired_faces(w, ink):
    """Remeasure both parallel faces, their midpoints and every retained cap."""
    rows = [ink[k] for k in w["sourceIds"]]
    test = _paired_require
    test(2 <= len(rows) <= 4 and all(r["shape"]["kind"] == "line" and
         r["id"].startswith("pdf:") and ":clip:" not in r["id"] and
         not r.get("layerCategoryOverride") for r in rows), "invalid paired face sources")
    pen = sum(r["strokeWidth"] for r in rows[:2])/2
    tol = .02*pen
    test(isfinite(pen) and pen > 0 and all(abs(r["strokeWidth"]-pen) <= tol for r in rows),
         "inconsistent wall pens")
    p, q = pair(rows[0]["shape"])
    local = _paired_local(p, q)
    x, y = sorted(pair(rows[1]["shape"]), key=local)
    lo, hi = local(x), local(y)
    width = abs((lo[1]+hi[1])/2)
    test(max(abs(lo[0]), abs(hi[0]-dist(p, q)), abs(lo[1]-hi[1])) <= .01*pen and
         3 <= width/pen <= 48 and abs(width-w["thickness"]) <= EPS and
         min(dist(p, q), dist(x, y)) >= 2.5*width, "inconsistent face width or length")
    ends = [(p, x), (q, y)]
    for tip, (l, r) in zip(pair(w), ends):
        test(dist(tip, tuple((a+b)/2 for a, b in zip(l, r))) <= tol, "wall tip off faces")
    capped = set()
    for row in rows[2:]:
        a, b = pair(row["shape"])
        caps = [lr for lr in ends if any(max(dist(l,a),dist(r,b)) <= 2*tol
                for l,r in (lr, lr[::-1]))]
        test(len(caps) == 1, "cap does not cross both wall faces")
        middle = tuple((x+y)/2 for x,y in zip(a,b))
        capped.add(min(pair(w),key=lambda z:dist(middle,z)))
        ends.remove(caps[0])
    return tol, capped


def _paired_swings(o, rows, width):
    """The direction is publishable only for a single forward arc seated on the jamb."""
    op = o["operation"]
    test = _paired_require
    a, b = pair(o)
    test(len(rows) == (4 if op == "DoubleSwing" else 2), "swing source count")
    leaves = []
    for arc, ray in zip(rows[::2], rows[1::2]):
        s = arc["shape"]
        test(s["kind"] == "arc" and ray["shape"]["kind"] == "line" and
             abs(abs(s["sweep"])-pi/2) <= .01, "missing quadrant or leaf")
        r = s["radius"]
        center = point(s["center"])
        p, q = sorted((a, b), key=lambda t: dist(center, t))
        offset, across = _paired_local(p, q)(center)
        tol = min(.004*r, .04*width)
        test(r > width and -tol <= offset <= .5*width and abs(across) <= tol, "off-jamb hinge")
        limits = [s["startAngle"], s["startAngle"]+s["sweep"]]
        tips = [(center[0]+r*cos(t), center[1]+r*sin(t)) for t in limits]
        # Resolve relative to the actual jamb axis even for a slightly inset pivot.
        axis = _unit(p,q)
        station = lambda t: _dot(axis, subtract(t, center))
        opened, closed = sorted(tips, key=lambda t: abs(station(t)))
        l, h = sorted(pair(ray["shape"]), key=lambda t: dist(center, t))
        test(max(abs(station(opened)), abs(cross(axis, subtract(closed,center))),
                 dist(l,center), dist(h,opened)) <= tol, "leaf does not match aperture arc")
        leaves.append((p, center, opened, closed, tol))
    p, center, opened, closed, tol = leaves[0]
    if len(leaves) == 2:
        q, center2, opened2, closed2, tol2 = leaves[1]
        test(p != q and dist(p,center) <= tol and dist(q,center2) <= tol2 and
             dist(closed,closed2) <= min(tol,tol2) and
             _dot(subtract(opened,center),subtract(opened2,center2)) > 0 and
             _dot(subtract(closed,p),subtract(q,p)) > 0 and
             _dot(subtract(closed2,q),subtract(p,q)) > 0, "unproved double swing")
        return
    resolved = dist(p,center) <= tol and dist(closed,q) <= tol
    test(abs(dist(a,b)-dist(center,opened)) <= tol and resolved == (op == "Hinged"),
         "inconsistent single swing")
    if resolved:
        swing, = o["swingObservations"]
        test(p == a and point(o["hinge"]) == point(swing["hinge"]) == center and
             swing["arcSourceId"] == rows[0]["id"] and swing["openLeafSourceIds"] == [rows[1]["id"]]
             and not swing.get("closedLeafSourceIds") and not swing.get("segmentSourceIds") and
             max(dist(point(swing["openTip"]),opened), dist(point(swing["closedTip"]),closed),
                 abs(swing["leafTolerance"]-tol)) <= EPS, "altered swing observation")


def _paired_rotor(a, b, rows, tol):
    mid = tuple((x+y)/2 for x,y in zip(a,b))
    radius = dist(a,b)/2
    test = _paired_require
    local = _paired_local(a,b)
    angle = lambda p: atan2(local(p)[1],local(p)[0]-radius) % tau
    axes, arcs, tips = [], [], [0.,pi]
    for row in rows[:4]:
        test(row["shape"]["kind"] == "line", "missing rotor spoke")
        p,q = sorted(pair(row["shape"]),key=lambda x: dist(mid,x))
        u = _unit(mid,q)
        test(dist(mid,p) <= tol and abs(dist(mid,q)-radius) <= tol and
             min(abs(_dot(u,_unit(a,b))),abs(cross(u,_unit(a,b)))) >= .2 and
             all(abs(_dot(u,v)) <= .005 or _dot(u,v) <= -.99999 for v in axes),
             "unsupported rotor spoke")
        axes.append(u)
        tips.append(angle(q))
    for row in rows[4:]:
        shape = row["shape"]
        if shape["kind"] == "arc":
            test(dist(point(shape["center"]),mid) <= tol and abs(shape["radius"]-radius) <= tol and
                 abs(abs(shape["sweep"])-tau) <= .005 and row.get("strokeWidth",0)>0,
                 "unsupported rotor ring")
            arcs.append((0.,tau))
        else:
            test(shape["kind"] == "line" and (row.get("strokeWidth",0)>0 or ":clip:" in row["id"])
                 and dist(*pair(shape)) < .18*radius and
                 all(abs(dist(mid,p)-radius) <= .002*radius for p in pair(shape)),
                 "unsupported ring chord")
            l,h = sorted(map(angle,pair(shape)))
            arcs.extend([(0.,l),(h,tau)] if h-l>pi else [(l,h)])
    test(len(axes)==4 and interval_union(arcs)>=.8*tau and
         sum(h-l for l,h in arcs)-interval_union(arcs)<=1e-5 and
         all(any(l-1e-4 <= t <= h+1e-4 for l,h in arcs) for t in tips), "incomplete rotor")


def _paired_symbol(o, rows, width):
    """Check the symbol independently of its published type and joint metadata."""
    test = _paired_require
    op = o["operation"]
    a,b = pair(o)
    length, tol = dist(a,b), width*.005
    local = _paired_local(a,b)
    test(1.5*width <= length <= 32*width and 0 < len(rows) <= 256, "implausible symbol extent")
    window = op in ("Glazed","Curtain","Bay","Corner")
    test(o["kind"] == ("Window" if window else "Door") and
         (op=="Hinged" or not o.get("swingObservations") and o.get("hinge") is None),
         "inconsistent aperture type")
    pens = [r["strokeWidth"] for r in (rows[:4] if op=="Revolving" else rows)]
    test(0 < min(pens) and max(pens) <= 1.01*min(pens), "missing symbol stroke")
    if op in ("Hinged","SwingUnresolved","DoubleSwing"):
        return _paired_swings(o,rows,width)
    if op == "Revolving":
        return _paired_rotor(a,b,rows,tol)
    if op in ("Glazed","Curtain"):
        rails, bars = [], []
        for row in rows:
            test(row["shape"]["kind"]=="line","missing glazing line")
            (x,y),(u,v) = sorted(map(local,pair(row["shape"])))
            if max(abs(x),abs(length-u),abs(y-v)) <= tol:
                rails.append((y+v)/2)
            else:
                test(u-x <= tol,"skewed mullion")
                bars.append(((x+u)/2,min(y,v),max(y,v)))
        rails.sort()
        test(len(rails) in (2,3) and abs(rails[-1]+rails[0]) <= tol and
             pens[0]+tol < rails[-1] <= .5*width+tol and
             (abs(rails[1])<=tol if len(rails)==3 else abs(rails[1]-.5*width)<=tol),
             "glazing not seated on both jambs")
        if op == "Glazed":
            test(len(rails)==3 and not bars,"missing middle pane rail")
        else:
            step = length/(len(bars)+1)
            test(2 <= len(bars) <= 32 and step>=width and all(
                max(abs(x-i*step),abs(lo-rails[0]),abs(hi-rails[-1])) <= tol
                for i,(x,lo,hi) in enumerate(sorted(bars),1)), "irregular glazing divisions")
        return
    test(all(r["shape"]["kind"]=="polyline" and not r["shape"]["closed"]
             and not r["shape"]["filled"] for r in rows), "missing open symbol outline")
    if op == "Corner":
        test(len(rows)==2,"missing corner rail")
        return
    row, = rows
    pts = [local(point(q)) for q in row["shape"]["points"]]
    if pts[0][0] > length/2:
        pts.reverse()
    if op == "Bay":
        left,(x,y),(u,v),right = pts
        test(dist(left,(0.,0.))<=tol and dist(right,(length,0.))<=tol and
             x>=width/2 and u-x>=width and abs(x+u-length)<=tol and abs(y-v)<=tol and
             abs(y)>=width and .4<=abs(y/x)<=3, "unsupported bay profile")
        return
    n = len(pts)-1
    test(4<=n<=64 and n%2==0,"invalid folded profile")
    step,lo,hi = length/n,pts[0][1],pts[1][1]
    test(all(abs(x-i*step)<=tol and abs(y-(hi if i%2 else lo))<=tol
             for i,(x,y)in enumerate(pts)) and .3<=abs(hi-lo)/step<=2 and
         (op=="Folding" and n<=8 and step>=width and abs(lo)<=tol and abs(hi)>width or
          op=="Shutter" and n>=12 and abs(hi+lo)<=tol and .1<=abs(lo/width)<=.4),
         "unproved folding or shutter pattern")


def _paired_corner(arms):
    """One jamb per arm, two common bent rails, no material at the elbow."""
    (a,h,t,ids,rows),(b,k,w,other,_) = arms
    test = _paired_require
    u,v = _unit(h,a), _unit(k,b)
    test(h==k and ids==other and abs(t-w)<=.005*t and abs(_dot(u,v))<=2e-5,
         "corner arms lack common frame")
    for row,d in zip(rows,(-.5*t,.5*t)):
        move = lambda p,axis: (p[0]+axis[0]*d,p[1]+axis[1]*d)
        ref = [move(a,v),move(move(h,u),v),move(b,u)]
        pts = list(map(point,row["shape"]["points"]))
        test(len(pts)==3 and min(max(map(dist,ref,x)) for x in (pts,pts[::-1])) <= .005*t,
             "corner rail does not return to both jambs")


def _paired_graph(page,raw,walls,openings):
    """Require a bijection of nodes and split edges in all three representations."""
    test = _paired_require
    graph = page["exteriorConnections"]
    test(raw["exteriorConnections"] == graph,"modified connection pass")
    nodes = keyed(graph["nodes"],"id")
    edges = keyed(graph["edges"],"id")
    points = {k:point(n["position"]) for k,n in nodes.items()}
    test(len(set(points.values()))==len(nodes),"duplicate joint")
    ids = {p:i for i,p in points.items()}
    incident, pieces = defaultdict(list), defaultdict(list)
    expected = Counter()
    for edge in edges.values():
        x,y = (edge[k] for k in ENDS)
        for end in (x,y):
            incident[end].append(edge)
        test(x!=y and edge["addsWallMaterial"] is False and edge["requiresReview"] is True,
             "invalid paired graph edge")
        if edge["kind"]=="Wall":
            owner, = edge["wallIds"]
            test(not edge["openingIds"] and edge["contributesWallMaterial"] is True and
                 edge["sourceIds"]==walls[owner]["sourceIds"] and edge["evidence"]=="paired_wall_visible_faces",
                 "missing wall source on graph")
            key = (owner,None)
        else:
            oid, = edge["openingIds"]
            o = openings[oid]
            test(edge["kind"]==o["kind"]+"Threshold" and edge["sourceIds"]==o["sourceIds"] and
                 edge["wallIds"]==sorted(o["hostWallIds"]) and edge["contributesWallMaterial"] is False and
                 edge["evidence"]=="paired_wall_jamb_threshold_no_material", "unproved threshold edge")
            key = (None,oid)
        pieces[key].append((points[x],points[y]))
        expected[(key,tuple(sorted((x,y))))] += 1
    for nid,n in nodes.items():
        links = incident[nid]
        test(links and n["degree"]==len(links) and all(sorted(n[field])==
             sorted({v for e in links for v in e[field]}) for field in ("openingIds","wallIds")),
             "invalid connection incidence")
    for selected in (False,True):
        g = page["wallGraph"] if selected else raw
        indices = {}
        keyed(g["nodes"],"id")
        for i,n in enumerate(g["nodes"]):
            p = point(n["position"])
            nid = ids.get(p)
            if nid is None and not selected:
                nid, = (k for k,t in points.items() if dist(t,p)<=EPS)
            test(nid is not None and (not selected or n["degree"]==len(incident[nid])) and
                 sorted(n["wallIds"])==sorted({wid for e in incident[nid] if e["kind"]=="Wall"
                                              for wid in e["wallIds"]}), "unmatched joint")
            indices[n["id"] if selected else i] = nid
        test(Counter(indices.values())==Counter(nodes.keys()),"missing or aliased joint")
        observed = Counter()
        for edge in g["edges"]:
            x,y = (indices[edge[k]] for k in (ENDS if selected else ("startNode","endNode")))
            test(len(edge["openingIds"])+len(edge["wallIds"])==1, "ambiguous graph owner")
            key = ((edge["wallIds"]or [None])[0], (edge["openingIds"]or [None])[0])
            observed[(key,tuple(sorted((x,y))))] += 1
            if selected:
                test(edge["contributesWallMaterial"] is bool(key[0]),"threshold became wall")
                if key[1]:
                    source = edges[edge["connectionId"]]
                    test((x,y)==tuple(source[k] for k in ENDS) and source["openingIds"]==edge["openingIds"]
                         and source["kind"]==edge["connectionKind"] and source["wallIds"]==edge["materialWallIds"]
                         and source["sourceIds"]==edge["sourceIds"],"unbound placement portal")
        test(expected==observed,"changed graph splits or incidence")
    # No gaps, reversed fragments, duplicate pieces or gratuitous splits.
    joins = {}
    for wid,oid in [(k,None) for k in walls]+[(None,k) for k in openings]:
        a,b = pair(walls[wid] if wid else openings[oid])
        path = sorted(pieces[wid,oid],key=lambda e:dist(a,e[0]))
        test(path and path[0][0]==a and path[-1][1]==b and all(
             subsegment((x,y),(a,b)) and dist(a,x)<dist(a,y) for x,y in path) and
             all(x[1]==y[0] for x,y in zip(path,path[1:])), "incomplete paired run")
        joints = [x for x,_ in path[1:]]
        test(all(len(incident[ids[p]])>=3 for p in joints),"unsupported split")
        if oid:
            joins[oid] = joints
    return joins, {points[k]:es for k,es in incident.items()}


def _paired_network(page,raw,ink,solids,openings,barriers):
    """Direct jambs use the native observation itself, without a replacement threshold."""
    test = _paired_require
    pdf = raw["pdfInput"]
    source = keyed(raw["openings"],"id")
    walls = keyed(raw["walls"],"id")
    decisions = keyed(raw["placementDecisions"],"wallId")
    rows = keyed(page["walls"],"wallId")
    test(pdf["route"]=="vector" and not pdf["bands"] and not pdf["rasterSourceIds"]
         and 4<=len(walls)<=256 and walls.keys()==barriers.keys()==decisions.keys()==rows.keys()
         and len(solids)==len(walls) and source and openings.keys()==source.keys()
         and any(o["kind"]=="Door" for o in source.values()), "missing paired network records")
    pens, caps = {}, {}
    for k,w in walls.items():
        d,row,body = decisions[k],rows[k],barriers[k]
        ids = w["sourceIds"]
        span, = body["spans"]
        peers = ({wid for n in raw["nodes"] if k in n["wallIds"] for wid in n["wallIds"]} |
                 {wid for o in source.values() if k in o["hostWallIds"] for wid in o["hostWallIds"]}) - {k}
        test(w["body"]==row["body"]=="ParallelFaces" and not w.get("curve") and
             not span.get("curve") and w["requiresReview"] is True and body["requiresReview"] is False
             and w["page"]==raw["pageNumber"] and sorted(d["supportWallIds"])==sorted(peers)
             and pair(span)==pair(w)==pair(row["centerLine"]) and row["spans"]==body["spans"]
             and row["thickness"]==body["thickness"]==w["thickness"] and not row["openingIntervals"]
             and row["sourceIds"]==body["sourceIds"]==ids==d["supportSourceIds"] and len(set(ids))==len(ids)
             and d["reason"]=="paired_wall_network" and d["status"]=="Ready" and row["decision"]==d
             and not d.get("placementExtent") and d["componentWallCount"]==len(walls)
             and d["openingIds"]==[key for key,o in source.items() if k in o["hostWallIds"]]
             and sorted(d["junctionNodeIds"])==sorted(n["id"] for n in raw["nodes"]
                      if k in n["wallIds"] and len(n["wallIds"])>1), "paired wall or junction changed")
        pens[k],caps[k] = _paired_faces(w,ink)
    splits, by_point = _paired_graph(page,raw,walls,source)
    elbows,support = defaultdict(list),{}
    for key,o in source.items():
        hosts = o["hostWallIds"]
        corner = o["operation"]=="Corner"
        test(o.get("evidence")=="PairedWallGap" and o["requiresReview"] is True and not o.get("physicalJambs")
             and o["page"]==raw["pageNumber"] and not {"placementThreshold","placementHostWallIds"} & o.keys()
             and openings[key]==dict(o,placementHostWallIds=hosts) and o["hostWallId"]==hosts[0]
             and len(hosts)==(1 if corner else 2) and len(set(hosts))==len(hosts),
             "changed native gap or hosts")
        a,b = pair(o)
        width = walls[hosts[0]]["thickness"]
        sources = {i for k in hosts for i in walls[k]["sourceIds"]}
        ids = [i for i in o["sourceIds"] if i not in sources]
        test(len(set(o["sourceIds"]))==len(o["sourceIds"]) and sources<=set(o["sourceIds"]),
             "missing paired host witnesses")
        symbol = [ink[i] for i in ids]
        _paired_symbol(o,symbol,width)
        for host,jamb,other in zip(hosts,(a,b),(b,a)):
            w = walls[host]
            test(jamb in pair(w) and abs(w["thickness"]-width)<=pens[host] and
                 (jamb in caps[host] or o["operation"] in ("Hinged","Glazed","Corner")) and
                 any(e["kind"]=="Wall" and e["wallIds"]==[host] for e in by_point[jamb]),
                 "missing direct jamb")
            far, = (p for p in pair(w) if p!=jamb)
            axis,outer = _unit(jamb,other),_unit(far,jamb)
            test(_dot(axis,outer)>0 and abs(cross(axis,outer))<=2e-5 and
                 abs(cross(axis,outer))*dist(a,b)<=.001*w["thickness"], "skewed host")
        approved = set(hosts)
        for tip in splits[key]:
            links = by_point[tip]
            edge, = [e for e in links if e["kind"]=="Wall"]
            stem, = edge["wallIds"]
            test(o["operation"]=="Bay" and len(links)==3 and tip in pair(walls[stem]) and
                 abs(_dot(_unit(a,b),_unit(*pair(walls[stem]))))<=4.5e-5, "unproved bay tee")
            approved.add(stem)
        # Check full aperture width, including stock stopping short of the axis.
        # Approved bodies have already been limited to one observed span each.
        test(coverage(bar(a,b,width),[(h,p) for h,p in solids if h not in approved])["unionArea"]<=EPS,
             "material crosses paired aperture")
        if corner:
            test(len(by_point[b])==2 and all(e["kind"]=="WindowThreshold" for e in by_point[b]),
                 "invalid glazing elbow")
            elbows[b].append((a,b,width,ids,symbol))
        support[key] = ["direct","corner" if corner else "direct"]
    for arms in elbows.values():
        _paired_corner(arms)
    return support


def hosted_openings(page, before, raw=None):
    """Check newly hosted stock apertures against both graphs and the physical solids."""
    openings = keyed(page["openings"], "id")
    previous = keyed(before["openings"], "id")
    barriers = keyed(page["barriers"], "wallId")
    local_doors = short_swing_links(page, raw)
    frame_links,frame_errors = frame_axis_links(page,raw,previous)
    sliders = pocket_links(page, raw)
    graph = page["exteriorConnections"]
    nodes = keyed(graph["nodes"], "id")
    ends, thresholds, by_node = defaultdict(list), defaultdict(list), defaultdict(list)
    portals = defaultdict(list)
    selected = defaultdict(list)
    ink = keyed(raw["primitives"], "id") if raw is not None else None
    selected_nodes = keyed(page["wallGraph"]["nodes"], "id")
    for edge in page["wallGraph"]["edges"]:
        selected[edge.get("connectionId")].append(edge)
        for key in edge["openingIds"]:
            portals[key].append(endpoints(selected_nodes, edge))
    for edge in graph["edges"]:
        for field in ENDS:
            by_node[edge[field]].append(edge)
        if edge["kind"] == "Wall":
            for end in ENDS:
                ends[edge[end]].append(edge)
        elif edge["kind"].endswith("Threshold"):
            for key in edge["openingIds"]:
                thresholds[key].append(edge)
    solids, _ = placed_material(page)
    attachments, errors, incidence = {}, [], {}
    errors.extend(frame_errors)
    measured_frames, _, measured_errors = _frame_receipts(page, raw, previous)
    errors.extend(measured_errors)
    blocked = []
    pixels,pixel_errors=pixel_links(page,raw)
    errors.extend(pixel_errors)
    errors.extend(raster_windows(page, raw, ink, solids, portals))
    errors.extend(raster_symbols(page, raw, ink, solids, portals))
    paired = {}
    if (any(o.get("evidence")=="PairedWallGap" for o in (*openings.values(),*(raw or {}).get("openings",())))
            or any((w.get("decision") or {}).get("reason")=="paired_wall_network" for w in page.get("walls",()))
            or any(d.get("reason")=="paired_wall_network" for d in (raw or {}).get("placementDecisions") or ())
            or any(e.get("evidence")=="paired_wall_jamb_threshold_no_material" for e in graph["edges"])):
        try:
            paired = _paired_network(page,raw,ink,solids,openings,barriers)
        except (KeyError, TypeError, IndexError, ArithmeticError, ValueError) as problem:
            errors.append(f"invalid paired wall network: {problem}")

    def nonmaterial(edge):
        matches = selected[edge["id"]]
        if len(matches) != 1:
            return False
        link = matches[0]
        return (edge.get("addsWallMaterial") is False and edge.get("contributesWallMaterial") is False
                and link.get("contributesWallMaterial") is False and not link["wallIds"]
                and link.get("connectionKind") == edge["kind"]
                and link["openingIds"] == (edge["openingIds"] if edge["kind"].endswith("Threshold") else [])
                and set(link.get("materialWallIds", [])) == set(edge["wallIds"])
                and endpoints(selected_nodes, link) == endpoints(nodes, edge))

    def corner_arm(contact):
        """One supported wall, a signed window threshold and a short clear return."""
        if (contact["kind"] != "WindowCornerContact" or contact.get("evidence") != RETURN
                or len(contact["openingIds"]) != 1 or len(contact["wallIds"]) != 1
                or not nonmaterial(contact)):
            return None
        key, host = contact["openingIds"][0], contact["wallIds"][0]
        opening = openings.get(key)
        if (host not in barriers or not opening or opening["kind"] != "Window"
                or opening.get("evidence") != "AuthoredExteriorBattWindow"
                or opening["placementHostWallIds"] != [host] or len(thresholds[key]) != 1
                or not opening.get("placementThreshold") or not opening["sourceIds"]):
            return None
        edge = thresholds[key][0]
        if (edge["kind"] != "WindowThreshold" or edge.get("evidence") != GLAZING
                or edge["openingIds"] != [key] or edge["wallIds"] != [host]
                or edge["endNodeId"] != contact["startNodeId"]
                or len(by_node[edge["endNodeId"]]) != 2 or not nonmaterial(edge)
                or selected[edge["id"]][0]["endNodeId"] != selected[contact["id"]][0]["startNodeId"]
                or set(opening["sourceIds"])-set(edge["sourceIds"])
                or set(edge["sourceIds"]) != set(contact["sourceIds"])):
            return None
        a, b = endpoints(nodes, edge)
        _, c = endpoints(nodes, contact)
        direct = ends[edge["startNodeId"]]
        if (len(direct) != 1 or direct[0]["wallIds"] != [host]
                or not direct[0]["contributesWallMaterial"]
                or not any(dist(a, p) <= EPS for s in barriers[host]["spans"] for p in pair(s))
                or (a, b) != pair(opening["placementThreshold"]) or portals[key] != [(a, b)]
                or dist(a, b) <= EPS or not EPS < dist(b, c) <= barriers[host]["thickness"]*.5 + EPS
                or not subsegment((b, point(opening["end"])), (a, c))
                or dist(point(opening["start"]), a) > EPS or dist(point(opening["end"]), a) < dist(a, b)-EPS):
            return None
        for _, poly in solids:
            hit = _polygon_clip(b, c, list(poly), strict=True)
            if hit and (hit[1]-hit[0])*dist(b, c) > EPS:
                return None
        return key, host, _unit(a, b), selected[contact["id"]][0]["endNodeId"]

    corners = set()
    for junction, links in by_node.items():
        if len(links) != 2 or not all(e["kind"] == "WindowCornerContact" and
                                      e["endNodeId"] == junction for e in links):
            continue
        a, b = map(corner_arm, links)
        if (a and b and a[0] != b[0] and a[1] != b[1] and a[3] == b[3]
                and abs(_dot(a[2], b[2])) <= EPS):
            corners.update((a[0], b[0]))
    for edge in graph["edges"]:
        if (edge["kind"] == "WindowCornerContact" or edge.get("evidence") == GLAZING) and (
                len(edge["openingIds"]) != 1 or edge["openingIds"][0] not in corners):
            errors.append(f"{edge['id']} unsupported corner return")
    for key, segments in portals.items():
        for a, b in segments:
            for owner, poly in solids:
                hit = _polygon_clip(a, b, list(poly), strict=True)
                if hit and (length := (hit[1]-hit[0])*dist(a, b)) > EPS:
                    blocked.append(dict(openingId=key, owner=owner, length=length))
                    errors.append(f"{key} blocked by {owner}")
    lost = sorted(k for k, o in previous.items() if o["placementHostWallIds"] and
                  (k not in openings or set(o["placementHostWallIds"])-set(openings[k]["placementHostWallIds"])))
    for key, opening in openings.items():
        hosts = opening["placementHostWallIds"]
        prior = previous.get(key)
        if len(set(hosts)) != len(hosts) or set(hosts)-barriers.keys():
            errors.append(f"{key} invalid host IDs")
            continue
        if key in paired:
            incidence[key] = paired[key]
            if prior and prior != opening:
                errors.append(f"{key} changed paired observation")
            if not prior:
                attachments[key] = dict(kind=opening["kind"],hostIds=hosts,offsets=[],pairedGap=True)
            continue
        if key in measured_frames:
            incidence[key] = ["direct", "direct"]
            if not prior or not prior["placementHostWallIds"]:
                attachments[key] = dict(kind=opening["kind"], hostIds=hosts, offsets=[], measuredFrame=True)
            continue
        if key in pixels:
            incidence[key]=["direct", "direct"]
            if prior and prior!=opening:
                errors.append(f"{key} changed pixel aperture")
            if not prior:
                attachments[key]=dict(kind="Window",hostIds=hosts,offsets=[],pixelGlazing=True)
            continue
        if key in frame_links:
            incidence[key] = ["direct", "direct"]
            if not prior or not prior["placementHostWallIds"]:
                attachments[key] = dict(kind=opening["kind"],hostIds=hosts,offsets=[],frameAxis=True)
            continue
        if key in sliders:
            if prior and any(prior.get(f) != opening.get(f) for f in
                                ("kind", "operation", "evidence", "start", "end", "hinge",
                                 "sourceIds", "swingObservations", "hostWallId", "hostWallIds")):
                errors.append(f"{key} changed sliding observation")
                continue
            incidence[key] = ["direct", "contact"]
            if not prior or not prior["placementHostWallIds"]:
                attachments[key] = dict(kind="Door", hostIds=hosts, offsets=[], sliding=True)
            continue
        if key in local_doors:
            new_return = not prior and opening.get("evidence")=="WallGapSwing"
            if not new_return and (not prior or any(prior.get(f) != opening.get(f) for f in
                                ("kind", "operation", "evidence", "start", "end", "hinge",
                                 "sourceIds", "swingObservations", "hostWallId", "hostWallIds", "physicalJambs"))):
                errors.append(f"{key} changed hinged observation")
                continue
            incidence[key] = ["direct", "direct"]
            if new_return:
                attachments[key] = dict(kind="Door", hostIds=hosts, offsets=[], paintedReturn=True)
            elif not prior["placementHostWallIds"]:
                kind = "shortSwing" if opening["evidence"] == "AuthoredShortSwingDoor" else "insulatedReturn"
                attachments[key] = dict(kind="Door", hostIds=hosts, offsets=[], **{kind: True})
            continue
        if hosts:
            if not portals[key]:
                errors.append(f"{key} missing selected portal")
            support = []
            if len(thresholds[key]) == 1:
                for field in ENDS:
                    adjacent = by_node[thresholds[key][0][field]]
                    direct = [e for e in adjacent if e["kind"] == "Wall" and set(hosts) & set(e["wallIds"])]
                    contacts = [e for e in adjacent if e["kind"] == "OpeningJambContact"
                                and e["openingIds"] == [key] and set(hosts) & set(e["wallIds"])]
                    shared = [e for e in adjacent if e["kind"].endswith("Threshold")
                              and key not in e["openingIds"]]
                    support.append("direct" if direct else "corner" if key in corners else "contact" if contacts
                                   else "shared" if shared else "unsupported")
            incidence[key] = support
            if "unsupported" in support:
                errors.append(f"{key} unsupported endpoint")
        if key in corners:
            if prior and any(prior[f] != opening[f] for f in ("kind","start","end","sourceIds")):
                errors.append(f"{key} changed corner observation")
            if not prior or not prior["placementHostWallIds"]:
                attachments[key] = dict(kind="Window", hostIds=hosts, offsets=[], corner=True)
            continue
        if not hosts or (prior and prior["placementHostWallIds"]):
            continue
        if len(hosts) != 2 or len(thresholds[key]) != 1 or not opening.get("placementThreshold"):
            errors.append(f"{key} missing threshold or changed observation")
            continue
        edge = thresholds[key][0]
        raster = (edge.get("evidence") == FRAMED and raster_frame(opening, raw, ink)
                  and (not prior or all(prior.get(f) == opening.get(f) for f in
                       ("kind", "operation", "start", "end", "sourceIds", "hinge", "swingObservations"))))
        framed = raster or edge.get("evidence") == FRAMED and prior and measured_door(opening, prior, ink)
        batt = (edge.get("evidence") == BATT and opening["kind"] == "Window"
                and opening.get("evidence") in ("FiniteWindowAssembly", "AuthoredExteriorBattWindow"))
        if not framed and (not prior or any(prior[f] != opening[f] for f in ("kind", "start", "end", "sourceIds"))):
            errors.append(f"{key} missing threshold or changed observation")
            continue
        a, b = pair(opening["placementThreshold"])
        if dist(a, b) <= EPS:
            errors.append(f"{key} empty threshold")
            continue
        if ((edge["evidence"] != STOCK and not framed and not batt)
                or ((framed or batt) and not nonmaterial(edge))
                or len(edge["wallIds"]) != 2 or set(hosts) != set(edge["wallIds"]) or edge["openingIds"] != [key]
                or edge["kind"] != opening["kind"]+"Threshold" or edge["addsWallMaterial"]
                or edge["contributesWallMaterial"] or (a, b) != endpoints(nodes, edge)
                or not opening["sourceIds"] or set(opening["sourceIds"])-set(edge["sourceIds"])
                or portals[key] not in ([(a, b)], [(b, a)])):
            errors.append(f"{key} portal evidence")
        offsets = []
        if framed:
            # Framed-door IDs are a set. Recover order from the actual two
            # wall endpoints and check that they map bijectively to the set.
            sides = [ends[edge[f]] for f in ENDS]
            if (any(len(s) != 1 or len(s[0]["wallIds"]) != 1 for s in sides)
                    or {s[0]["wallIds"][0] for s in sides} != set(hosts)):
                errors.append(f"{key} ambiguous framed hosts")
                continue
            hosts = [s[0]["wallIds"][0] for s in sides]
        for i, (host, jamb, other, frame) in enumerate(zip(hosts, (a, b), (b, a), pair(opening), strict=True)):
            incident = ends[edge[ENDS[i]]]
            wall = barriers[host]
            distance = min(dist(jamb, p) for s in wall["spans"] for p in pair(s))
            axis = _unit(jamb, other)
            delta = subtract(frame, jamb)
            inset, shift = _dot(delta, axis), abs(cross(axis, delta))
            offsets.append(dict(inset=inset, transverse=shift, terminalError=distance))
            if (len(incident) != 1 or incident[0]["wallIds"] != [host]
                    or not incident[0]["contributesWallMaterial"] or distance > EPS
                    or inset < -EPS or max(inset, shift) > wall["thickness"]*.5 + EPS):
                errors.append(f"{key} jamb {i} incidence or offset")
        attachments[key] = dict(kind=opening["kind"], hostIds=hosts, offsets=offsets)
    return dict(hostedBefore=sum(bool(o["placementHostWallIds"]) for o in previous.values()),
                hostedAfter=sum(bool(o["placementHostWallIds"]) for o in openings.values()),
                bothEndsOnWalls=sum(len(s) == 2 and set(s) <= {"direct", "contact"}
                                    for s in incidence.values()),
                supportCounts=dict(Counter("/".join(sorted(s)) or "noThreshold" for s in incidence.values())),
                sharedJambThresholds={key: dict(kind=openings[key]["kind"],
                                               hosts=openings[key]["placementHostWallIds"],
                                               supports=incidence.get(key, []))
                                      for key, edges in thresholds.items() if any(
                                          e.get("evidence") == "authored_exterior_shared_jamb_threshold_no_material"
                                          for e in edges)},
                endpointSupport=incidence,
                gainedByKind=dict(Counter(a["kind"] for a in attachments.values())),
                checkedPortalSegments=sum(map(len, portals.values())), blockedSegments=blocked,
                lostHosts=lost, attachments=attachments, errors=errors)


def inside(p, poly):
    x, y = p
    return sum((ay > y) != (by > y) and x < ax + (bx-ax)*(y-ay)/(by-ay)
               for (ax, ay), (bx, by) in _segments(poly)) % 2 == 1


def footprint_label(tag, polygon, primitives):
    """Check the unique source text row where only an area was initially annotated."""
    if tag.get("label") or not tag.get("floorFootprint") or len(tag["areaSourceIds"]) != 1:
        return None
    floor = list(map(point, tag["floorFootprint"]["polygon"]))
    reference = next((p for p in primitives if p["id"] == tag["areaSourceIds"][0]), None)
    if not reference or not reference.get("layer") or reference["shape"]["kind"] != "text":
        return None
    h = reference["shape"]["height"]
    candidates = []
    for row in primitives:
        shape = row["shape"]
        if shape["kind"] != "text" or row.get("layer") != reference["layer"]:
            continue
        p, value = point(shape["at"]), shape["value"]
        dx, dy = subtract(p, point(tag["anchor"]))
        if (abs(shape["height"]-h) <= h*.01 and .75*h <= abs(dy) <= 1.8*h
                and abs(dx) <= .5*h*len(value) and any(c.isalpha() for c in value)
                and not any(c.isnumeric() for c in value) and inside(p, floor) and inside(p, polygon)):
            candidates.append((row["id"], value))
    return candidates[0] if len(candidates) == 1 else None


def net_floor_label(room, tag, polygons, primitives):
    """A conflicting sketch label can yield only to a unique row on the measured floor layer."""
    links = [n for n in polygons if n.get("roomId") == room["id"]]
    if len(links) != 1 or len(tag.get("areaSourceIds", ())) != 1:
        return None
    net = links[0]
    area = net.get("netAreaSquareMeters")
    if (not net.get("requiresReview") or not area or area != room.get("netAreaSquareMeters")
            or not net.get("id") or net["id"] != room.get("netAreaId")
            or net.get("areaSourceIds") != tag["areaSourceIds"]
            or net.get("printedAreaSquareMeters") != tag["areaSquareMeters"]
            or abs(area-tag["areaSquareMeters"]) > .050001):
        return None
    floor = list(map(point, net.get("polygon", ())))
    anchor = point(tag["anchor"])
    boundary = net.get("boundarySourceIds", ())
    if len(floor) < 3 or not _simple(floor) or not inside(anchor, floor) or len(boundary) != len(floor):
        return None
    ink = keyed(primitives, "id")
    source = ink.get(tag["areaSourceIds"][0], {})
    shape = source.get("shape", {})
    layer = source.get("layer")
    if (not layer or shape.get("kind") != "text" or point(shape["at"]) != anchor
            or not (shape.get("height") or 0.) > 0 or len(set(boundary)) != len(boundary)):
        return None
    for k, ends in zip(boundary, _segments(floor), strict=True):
        item = ink.get(k, {})
        if (item.get("layer") != layer or item.get("shape", {}).get("kind") != "line"
                or max(map(dist, ends, pair(item["shape"]))) > EPS):
            return None
    # Reconstruct the expected text directly from the floor, axis polygon,
    # and original area anchor. Neither exported name is used as a search key.
    candidate = footprint_label(dict(tag, label=None, floorFootprint=net),
                                list(map(point, room["polygon"])), primitives)
    if candidate and candidate == (net.get("labelSourceId"), net.get("label")):
        return candidate
    return None


def area_outliers(rooms):
    """Compare ratios on the same sheet only. Axis area includes part of each wall."""
    claimed = set()
    ratios = {}
    for key, room in rooms.items():
        printed, sources = room.get("printedAreaSquareMeters"), room.get("areaSourceIds")
        if printed and printed > 0 and sources and not claimed.intersection(sources):
            ratios[key] = log(room["areaDrawingUnitsSquared"]/printed)
            claimed.update(sources)
    if len(ratios) < 4:
        return {}
    center = median(ratios.values())
    deviation = {k: abs(v-center) for k, v in ratios.items()}
    limit = max(log(1.5), 4.5*median(deviation.values()))
    return {k: ("ReviewAreaOutlier" if v > limit else "WithinPageRange") for k, v in deviation.items()}


def dimension_scale(record, ink):
    """Recover the nominal PDF scale from independent dimension lines on both axes."""
    count = record.get("scaleDimensionCount")
    ids = record.get("scaleSourceIds", ())
    if (type(count) is not int or not 6 <= count <= 20 or len(ids) != 6*count
            or len(set(ids[::6])) != count or len(set(ids[1::6])) != count):
        return None
    lengths = [set(), set()]
    ratios = set()
    for i in range(0, len(ids), 6):
        group = ids[i:i+6]
        if len(set(group)) != 6 or set(group)-ink.keys():
            return None
        text, base, *marks = [ink[k] for k in group]
        label, layer = text["shape"], text.get("layer")
        if (not layer or label.get("kind") != "text" or label["height"] <= 0
                or not re.fullmatch(r"[1-9][0-9]{0,2}(?:[ \u00a0\u202f][0-9]{3})*|[1-9][0-9]{3,9}", label["value"].strip())
                or any(t.get("layer") != layer or t["shape"].get("kind") != "line"
                       or not (t.get("strokeWidth") or 0) > 0 for t in [base]+marks)):
            return None
        mm = int("".join(label["value"].split()))
        a, b = pair(base["shape"])
        h = label["height"]
        pen = base["strokeWidth"]
        length = dist(a, b)
        vertical = abs(a[1]-b[1]) > abs(a[0]-b[0])
        axis = (0., -1.) if vertical else (1., 0.)
        tol = pen*.1
        midpoint = tuple((u+v)/2 for u,v in zip(a,b))
        delta = subtract(midpoint, point(label["at"]))
        if (length < 4*h or pen > h*.1 or abs(cross(axis, subtract(a,b))) > tol
                or not .05*h <= cross(axis, delta) <= .5*h or not .3*h <= _dot(axis, delta) <= 2*h):
            return None
        for j, stroke in enumerate(marks):
            local = [subtract(p, (a,b)[j//2]) for p in pair(stroke["shape"])]
            x, y = [_dot(axis,p) for p in local]
            u, v = [cross(axis,p) for p in local]
            if abs(stroke["strokeWidth"]-pen) > tol or min(u,v) > -.1*h or max(u,v) < .1*h:
                return None
            if j%2 == 0:
                if max(abs(x),abs(y)) > tol:
                    return None
            elif (max(abs(x+y), abs(u+v), abs(abs(x)-abs(u))) > tol or abs(x) > h):
                return None
        ratio = round(mm*72/(25.4*length))
        if (not 1 <= ratio <= 10000 or abs(length*ratio*25.4/72-mm) > .5001
                or mm in lengths[vertical]):
            return None
        ratios.add(ratio)
        lengths[vertical].add(mm)
    if len(ratios) == 1 and all(2 <= len(v) <= 10 for v in lengths):
        return ratios.pop()*25.4/72
    return None


def offset_area(row, tag, poly, ink, rooms, annotations, layer):
    """Accept an offset text origin only with a single aligned pair and owning room."""
    if (row.get("annotationBasis") != "AlignedOffsetPairInSingleRoom"
            or row.get("roomId") not in rooms or len(tag["areaSourceIds"]) != 1
            or not tag.get("labelSourceId") or tag["labelSourceId"] != row.get("labelSourceId")
            or any(inside(point(t["anchor"]), poly) for t in annotations)):
        return False
    title = ink.get(tag["labelSourceId"], {})
    name = title.get("shape", {})
    number = ink[tag["areaSourceIds"][0]]["shape"]
    height = number.get("height", 0.)
    if (title.get("layer") != layer or name.get("kind") != "text" or number.get("kind") != "text"
            or not name.get("value") or name["value"] != tag.get("label")
            or name["value"] != row.get("label") or not height > 0.
            or not height <= name["height"] <= 2.5*height):
        return False
    origin, anchor = point(name["at"]), point(number["at"])
    if (anchor != point(tag["anchor"]) or abs(origin[0]-anchor[0]) > EPS
            or not .75*height <= anchor[1]-origin[1] <= 2.5*height
            or not any(abs(a[0]-b[0]) <= EPS and EPS < a[0]-origin[0] <= 1.5*height
                       and min(a[1], b[1]) < origin[1] and max(a[1], b[1]) > anchor[1]
                       for a,b in _segments(poly))):
        return False
    for key,room in rooms.items():
        axis = list(map(point,room["polygon"]))
        if key == row["roomId"]:
            if (not all(inside(p,axis) for p in [origin,anchor,*poly])
                    or [t for t in annotations if inside(point(t["anchor"]),axis)] != [tag]):
                return False
        elif inside(origin,axis) or inside(anchor,axis):
            return False
    return True


def measured_areas(report, annotations, primitives, explicit_scale_ids=()):
    """Net contours on the page are independent of graph-room closure and axis area."""
    rows = report.get("sourceNetAreas", [])
    rooms = keyed(report["rooms"], "id")
    linked = {room.get("netAreaId"):key for key,room in rooms.items() if room.get("netAreaId")}
    expected = {v["id"]:v["roomId"] for v in rows if v.get("roomId")}
    if (linked != expected or len(linked) != sum(bool(v.get("netAreaId")) for v in rooms.values())
            or any(bool(v.get("netAreaId")) != bool(v.get("netAreaSquareMeters")) for v in rooms.values())):
        return ["inconsistent net area links"]
    if not rows:
        return []
    errors = []
    if (len(rows) < 3 or len({t["id"] for t in rows}) != len(rows)
            or len({tuple(t["areaSourceIds"]) for t in rows}) != len(rows)
            or len({t["printedAreaSquareMeters"] for t in rows}) < 2):
        errors.append("ambiguous net area inventory")
    ink = keyed(primitives,"id")
    first = rows[0]
    fields = ("scaleBasis","scaleDimensionCount","scaleSourceIds","millimetersPerDrawingUnit")
    if any(any(t.get(k)!=first.get(k) for k in fields) for t in rows):
        errors.append("inconsistent net scale evidence")
    scale = first.get("millimetersPerDrawingUnit")
    ids = first.get("scaleSourceIds")
    if (not scale or not isfinite(scale) or scale <= 0. or not ids or set(ids)-ink.keys()):
        return errors + ["invalid net scale"]
    if first.get("scaleBasis") == "NativeArchitecturalDimensions":
        measured = dimension_scale(first, ink)
        if not measured or abs(measured-scale) > EPS:
            errors.append("unsupported architectural scale")
    elif first.get("scaleBasis") or first.get("scaleDimensionCount") is not None:
        errors.append("unrecognised net scale evidence")
    else:
        # A calibrated dimension can cite numeric witness labels alongside
        # the scale legend. Require both bound calibration and an agreeing
        # printed ratio before distinguishing lengths from printed scales.
        bound = set(explicit_scale_ids)
        legend = any(
            (m := re.fullmatch(r"1\s*:\s*([0-9]+)", ink[k]["shape"].get("value", "").strip()))
            and abs(int(m.group(1))*25.4/72-scale) <= EPS
            for k in ids if k in bound and ink[k]["shape"].get("kind") == "text"
        )
        for key in ids:
            shape = ink[key]["shape"]
            if shape.get("kind") != "text":
                if key not in explicit_scale_ids:
                    errors.append("missing explicit scale provenance")
                continue
            match = re.fullmatch(r"(?:(?:scale|målestokk|skala)\s*:?\s*)?1\s*:\s*([0-9]+)",
                                 shape["value"].strip(), re.IGNORECASE)
            if (not match and legend and key in bound
                    and re.fullmatch(r"[0-9]{1,3}(?:[ \u00a0\u202f]?[0-9]{3})+", shape["value"].strip())
                    and any(ink[k]["shape"].get("kind") == "line" for k in ids if k in bound)):
                continue
            if not match or abs(int(match.group(1))*25.4/72-scale) > EPS:
                errors.append("unsupported printed scale")
    for row in rows:
        key = row["id"]
        poly = list(map(point,row["polygon"]))
        boundary = row.get("boundarySourceIds",[])
        ids = row.get("areaSourceIds",[])
        tags = [t for t in annotations if t.get("areaSourceIds") == ids]
        if (not row.get("requiresReview") or not _simple(poly) or not ids or len(tags) != 1
                or not boundary or len(set(boundary)) != len(boundary)
                or set(boundary+ids)-ink.keys()):
            errors.append(f"{key} invalid measured outline")
            continue
        layer = ink[ids[0]].get("layer")
        aligned = (offset_area(row,tags[0],poly,ink,rooms,annotations,layer) if row.get("annotationBasis")
                   else inside(point(tags[0]["anchor"]),poly))
        if (not layer or any(ink[k].get("layer") != layer for k in ids+boundary)
                or any(ink[k]["shape"]["kind"] != "text" for k in ids)
                or any(t != tags[0] and inside(point(t["anchor"]),poly) for t in annotations)
                or not aligned
                or tags[0]["areaSquareMeters"] != row["printedAreaSquareMeters"]):
            errors.append(f"{key} mismatched net-area anchor")
        if len(boundary) == 1:
            shape = ink[boundary[0]]["shape"]
            pts = list(map(point,shape.get("points", ())))
            if pts and pts[0] == pts[-1]:
                pts.pop()
            valid = shape.get("closed") and not shape.get("filled") and pts == poly
        else:
            valid = len(boundary) == len(poly) and all(
                ink[k]["shape"]["kind"]=="line" and max(map(dist,pair(ink[k]["shape"]),edge)) <= 1e-4
                for k,edge in zip(boundary,_segments(poly)))
        if not valid:
            errors.append(f"{key} mismatched source contour")
        source_area = abs(signed_area(poly))
        m2 = source_area*(scale/1000)**2
        if (abs(row["areaDrawingUnitsSquared"]-source_area) > max(EPS, source_area*1e-9)
                or abs(m2-row["netAreaSquareMeters"]) > EPS or abs(m2-row["printedAreaSquareMeters"]) > .050001):
            errors.append(f"{key} inconsistent measured area")
        if row.get("roomId"):
            room = rooms[row["roomId"]]
            if room.get("areaSourceIds") != ids or room.get("netAreaSquareMeters") != row["netAreaSquareMeters"]:
                errors.append(f"{key} inconsistent room measurement")
    return errors


def _framed_packet(page):
    ready = {w["wallId"] for w in page.get("walls",()) if w["decision"]["status"]=="Ready"
             and w["decision"].get("reason") in ("source_bounded_framed_stock","source_bounded_stud_return")
             and len(w["sourceIds"])>=4}
    return bool(ready and page["barriers"]) and all(
        b["wallId"] in ready and len(b["sourceIds"])>=4 for b in page["barriers"])


def _unresolved_face(boundary, openings, segments, ink, annotations, *, framed=False):
    poly = list(map(point,boundary["polygon"]))
    if (not _simple(poly) or len(poly)<4 or boundary["annotationCount"]!=0
            or not boundary["requiresReview"] or any(inside(point(tag["anchor"]),poly) for tag in annotations)
            or abs(signed_area(poly)-boundary["areaDrawingUnitsSquared"])>max(EPS,abs(signed_area(poly))*1e-9)):
        return False
    ids,walls = set(),set()
    for a,b in _segments(poly):
        edge, = segments[tuple(sorted((a,b)))]
        ids.update(edge["openingIds"])
        walls.update(edge["wallIds"])
    if (not ids or sorted(ids)!=boundary["openingIds"] or sorted(walls)!=boundary["wallIds"]
            or not any(o["id"] in ids and o["kind"]=="Door" for o in openings)):
        return False
    internal,arcs = [],set()
    for o in openings:
        sliding = framed and o["evidence"]=="CappedBypassDoor" and o.get("operation")=="Sliding"
        if (o["id"] in ids or o["kind"]!="Door" or not sliding and o.get("operation")!="Hinged"
                or not (sliding or o.get("evidence")=="WallGapSwing" or framed and o.get("evidence")=="CappedLayeredSwing")
                or o.get("placementHostWallIds") and not framed
                or not sliding and not o.get("swingObservations")):
            continue
        a,b = pair(o)
        if not all(inside(_scaled(a,subtract(b,a),f),poly) for f in (.1,.5,.9)):
            continue
        if o.get("placementHostWallIds"):
            x,y = pair(o["placementThreshold"])
            portal, = segments[tuple(sorted((x,y)))]
            if (len(set(o["placementHostWallIds"]))!=2 or portal["openingIds"]!=[o["id"]]
                    or portal["connectionKind"]!="DoorThreshold" or portal["contributesWallMaterial"]
                    or portal["materialWallIds"]!=o["placementHostWallIds"]
                    or not all(inside(_scaled(x,subtract(y,x),f),poly) for f in (.1,.5,.9))):
                return False
        for s in o.get("swingObservations",()):
            tag = s["arcSourceId"]
            sources = {tag,*s["openLeafSourceIds"]}
            if (tag in arcs or len(sources)<2 or sources-set(o["sourceIds"]) or sources-ink.keys()
                    or not o["requiresReview"] or bool(o.get("placementThreshold"))!=bool(o.get("placementHostWallIds"))):
                return False
            arc = ink[tag]["shape"]
            hinge,u,v = (point(s[k]) for k in ("hinge","openTip","closedTip"))
            if o.get("evidence")=="CappedLayeredSwing":
                # The individual caps, panels and tags are replayed by layered_swing.
                n = len(o["swingObservations"])
                if (arc["kind"]!="arc" or point(arc["center"])!=hinge or n>2
                        or not .94*dist(a,b)<=n*arc["radius"]<=1.08*dist(a,b)
                        or min(dist(hinge,p) for p in (a,b))>.22*arc["radius"]):
                    return False
                arcs.add(tag)
                continue
            if (arc["kind"]!="arc" or point(arc["center"])!=hinge
                    or not .8*dist(a,b)<=arc["radius"]<=1.1*dist(a,b)
                    or not 0<s["leafTolerance"]<=.1*arc["radius"]
                    or min(max(dist(hinge,x),dist(v,y)) for x,y in ((a,b),(b,a)))>.25*dist(a,b)
                    or not any(min(max(dist(x,hinge),dist(y,u)),max(dist(y,hinge),dist(x,u)))<=s["leafTolerance"]
                               for sid in s["openLeafSourceIds"] for x,y in _frame_paths(ink[sid]))):
                return False
            arcs.add(tag)
        internal.append(o["id"])
    return len(internal)>=(1 if framed else 2) and sorted(internal)==boundary["interiorOpeningIds"]


def _shell_corner(edges, i, poly, solids, graph):
    """A partition T on the perimeter may use only its two facing through arms."""
    n = len(edges)
    cid = edges[i]["connectionId"]
    j = i if edges[(i+1)%n].get("connectionId")==cid else i-1
    arms = [edges[j],edges[(j+1)%n]]
    left,right = edges[j-1],edges[(j+2)%n]
    keys = left["wallIds"]+right["wallIds"]
    owners = arms[0]["materialWallIds"]
    tee = arms[0]["connectionKind"]=="SourceBackedPartitionT"
    if (len(keys)!=2 or len(set(keys))!=2 or not left["contributesWallMaterial"] or not right["contributesWallMaterial"]
            or len(set(owners))!=(3 if tee else 2) or set(keys)-set(owners) or set(owners)-solids.keys()
            or not 4<=len(arms[0]["sourceIds"])<=64
            or any(not 4<=len(solids[k]["sourceIds"])<=64 or
                   set(solids[k]["sourceIds"])-set(arms[0]["sourceIds"]) for k in owners)
            or any(a["connectionKind"]!=("SourceBackedPartitionT" if tee else "SourceBackedLiningContact")
                   or a["wallIds"] or a["openingIds"] or a["contributesWallMaterial"] is not False
                   or a.get("connectionId")!=cid or a["materialWallIds"]!=owners
                   or not a.get("sourceIds") or a["sourceIds"]!=arms[0]["sourceIds"] for a in arms)):
        return False
    l,p,h,q,r = [poly[k%n] for k in range(j-1,j+4)]
    d,f = _unit(p,h),_unit(h,q)
    if min(_dot(_unit(l,p),d),_dot(_unit(q,r),f))<.9999:
        return False
    for k,end in zip(keys,(p,q)):
        if (not set(solids[k]["sourceIds"])<=set(arms[0]["sourceIds"])
                or not any(end in pair(span) for span in solids[k]["spans"])):
            return False
    if tee:
        third, = set(owners)-set(keys)
        w = solids[third]["thickness"]
        branch = [e for e in graph if e.get("connectionId")==cid and e not in arms]
        return (len(branch)==1 and branch[0]["sourceIds"]==arms[0]["sourceIds"]
                and branch[0]["materialWallIds"]==owners and branch[0]["contributesWallMaterial"] is False
                and branch[0]["endNodeId"]==arms[0]["endNodeId"]==arms[1]["endNodeId"]
                and _dot(_unit(l,p),_unit(q,r))>.999999 and max(abs(dist(h,z)-w/2) for z in (p,q))<.02*w
                and any(inside(tip,poly) and abs(dist(h,tip)-solids[keys[0]]["thickness"]/2)<.02*w
                        and abs(_dot(_unit(h,tip),_unit(l,p)))<=.01
                        for span in solids[third]["spans"] for tip in pair(span)))
    if abs(_dot(d,f))<.02:
        return all(abs(dist(h,end)-solids[k]["thickness"]/2)<.02*solids[k]["thickness"]
                   for k,end in zip(keys,(q,p)))
    if _dot(d,f)<=.999:
        return False
    w,t = [solids[k]["thickness"] for k in keys]
    shared = set(solids[keys[0]]["sourceIds"]) & set(solids[keys[1]]["sourceIds"])
    return (all(.475<=dist(h,z)/solids[k]["thickness"]<=.525 for z,k in zip((p,q),keys))
            or len(shared)==2 and abs(w-t)<=.018*max(w,t) and .65<=dist(p,q)/w<=1.55
            and dist(_scaled(p,subtract(q,p),.5),h)<EPS)


def _final_exterior(page, polygons, nodes):
    """Cancel shared room segments and recover each outer threshold's signed side."""
    packet=page.get("placementExteriorReconstruction")
    if packet is None:
        return {}
    rings=packet.get("boundaryCandidates",[])
    uncertain=page["placementRoomReconstruction"]["uncertainBoundaries"]
    shell=packet.get("basis")=="FinalWallGraphShell"
    if len(rings)!=1 or not packet.get("requiresReview") or page["exteriorConnections"]["boundaryCandidates"]:
        return None
    if shell:
        pure = _framed_packet(page)
        if (not uncertain or (not pure and (polygons or len(uncertain)!=1))
                or any(u["reason"]!="UnresolvedInteriorPartitions" or
                       len(set(u.get("interiorOpeningIds",())))<(1 if pure else 2) for u in uncertain)):
            return None
        polygons=dict(polygons)
        for i,face in enumerate(uncertain):
            polygons[("unresolved",i)] = list(map(point,face["polygon"]))
    elif packet.get("basis")!="FinalWallGraphRoomUnion" or len(polygons)<2 or uncertain:
        return None
    ring=rings[0]
    graph=page["wallGraph"]["edges"]
    poly=list(map(point,ring["polygon"]))
    order=ring["nodeIds"]
    indices=ring["edgeIndices"]
    area=signed_area(poly)
    if (ring.get("exteriorStatus")!="source_supported_final_wall_axis_cycle" or not ring.get("closed")
            or not ring.get("requiresReview") or len(poly)<4 or not _simple(poly) or area<=0
            or not len(poly)==len(order)==len(set(order))==len(indices)==len(set(indices))
            or any(type(t) is not int or not 0<=t<len(graph) for t in indices)
            or any(k not in nodes or point(nodes[k]["position"])!=p for k,p in zip(order,poly))
            or abs(area-ring["areaDrawingUnitsSquared"])>area*1e-9
            or abs(area-sum(signed_area(p) for p in polygons.values()))>area*1e-9):
        return None
    sides={}
    for room,face in polygons.items():
        for segment in _segments(face):
            if segment in sides:
                return None
            sides[segment]=room
    if {z for z in sides if z[::-1] not in sides}!=set(_segments(poly)):
        return None
    edges=[graph[i] for i in indices]
    solids=keyed(page["barriers"],"wallId")
    openings=keyed(page["openings"],"id")
    if shell:
        interior = [k for f in uncertain for k in f["interiorOpeningIds"]]
        permitted = ("WallGapSwing","CappedLayeredSwing","CappedBypassDoor") if pure else ("WallGapSwing",)
        if len(set(interior))!=len(interior) or any(
                k not in openings or openings[k].get("evidence") not in permitted
                or not pure and openings[k].get("placementHostWallIds")
                or k in ring["openingIds"] or not all(inside(z,poly) for z in pair(openings[k]))
                for k in interior):
            return None
    windows,doors,owners,used=[],{},set(),set()
    for i,(a,b) in enumerate(_segments(poly)):
        e=edges[i]
        if {e[k] for k in ENDS}!={order[i],order[(i+1)%len(order)]} or e.get("curve"):
            return None
        if e["contributesWallMaterial"]:
            if len(e["wallIds"])!=1 or e["openingIds"] or e["wallIds"][0] not in solids:
                return None
            owners.add(e["wallIds"][0])
            continue
        if (shell or _framed_packet(page)) and ":framed-corner:" in (e.get("connectionId") or ""):
            if not _shell_corner(edges,i,poly,solids,graph):
                return None
            continue
        if ":composite-joint:" in (e.get("connectionId") or ""):
            # Traverse a verified double-arm mitre in either direction, also
            # when the shared vertex wraps around the start of the polygon.
            n = len(edges)
            j = i if edges[(i+1)%n].get("connectionId")==e["connectionId"] else i-1
            arms = [edges[j],edges[(j+1)%n]]
            left,right = edges[j-1],edges[(j+2)%n]
            keys = left["wallIds"]+right["wallIds"]
            if (not left["contributesWallMaterial"] or not right["contributesWallMaterial"]
                    or len(keys)!=2 or len(set(keys))!=2 or set(keys)-solids.keys()
                    or any(arm.get("connectionId")!=e["connectionId"] or arm["openingIds"] or arm["wallIds"]
                           or arm.get("connectionKind")!="SourceBackedLiningContact"
                           or arm.get("contributesWallMaterial") is not False or set(arm["materialWallIds"])!=set(keys)
                           or arm.get("sourceIds")!=e.get("sourceIds") for arm in arms)
                    or len(set(e.get("sourceIds",())))!=2):
                return None
            l,p,h,q,r = [poly[k%n] for k in range(j-1,j+4)]
            if (_dot(_unit(l,p),_unit(p,h))<.999999 or _dot(_unit(h,q),_unit(q,r))<.999999
                    or abs(_dot(_unit(p,h),_unit(h,q)))>1e-6):
                return None
            for end,k,opposite in zip((p,q),keys,keys[::-1]):
                t = solids[opposite]["thickness"]
                if (abs(dist(end,h)-t/2)>.002*t or not set(e["sourceIds"])&set(solids[k]["sourceIds"])
                        or not any(end in pair(span) for span in solids[k]["spans"])):
                    return None
            continue
        left,right=edges[i-1],edges[(i+1)%len(edges)]
        pair_ids=left["wallIds"]+right["wallIds"]
        if (e["wallIds"] or not left["contributesWallMaterial"] or not right["contributesWallMaterial"]
                or len(set(pair_ids))!=2 or set(e["materialWallIds"])!=set(pair_ids)
                or set(pair_ids)-solids.keys()):
            return None
        d=_unit(a,b)
        dirs=(_unit(poly[i-1],a),_unit(b,poly[(i+2)%len(poly)]))
        if not e["openingIds"]:
            j=1 if _dot(d,dirs[0])>.9999 else 0
            half=solids[pair_ids[j]]["thickness"]*.5
            if (e["connectionKind"]!="SourceBackedLiningContact" or not e.get("sourceIds")
                    or _dot(d,dirs[1-j])<.9999 or abs(_dot(*dirs))>.001 or abs(dist(a,b)-half)>.001*half):
                return None
            continue
        if len(e["openingIds"])!=1:
            return None
        key=e["openingIds"][0]
        o=openings.get(key,{})
        if (key in used or not o.get("placementThreshold") or not o.get("sourceIds")
                or set(pair(o["placementThreshold"]))!={a,b} or set(o["placementHostWallIds"])!=set(pair_ids)
                or any(_dot(z,d)<.9999 for z in dirs) or e["connectionKind"]!=o["kind"]+"Threshold"):
            return None
        used.add(key)
        if o["kind"]=="Door":
            doors[key]=(sides[a,b],int(pair(o["placementThreshold"])[0]==a))
        elif o["kind"]=="Window":
            windows.append(d)
        else:
            return None
    widths=[solids[w]["thickness"] for w in owners]
    if (len(owners)<4 or not doors or owners!=set(ring["wallIds"]) or used!=set(ring["openingIds"])
            or shell and pure and any(o["kind"]=="Window" and k not in used for k,o in openings.items())
            or max(widths)>(1.03 if shell else 1.02)*min(widths) or area<16*max(widths)**2
            or not any(_dot(u,v)<-.99 for u in windows for v in windows)):
        return None
    return {} if shell else doors


def _shared_floor(room, poly, anchors, primitives, t, observed):
    """Two source floor fills can share a room. No separator may cross their shared edge."""
    zones = room.get("floorZones") or []
    if (room.get("roomBasis")!="SharedOpenFloor" or len(anchors)!=2 or len(zones)!=2
            or len({z["floorSourceId"] for z in zones})!=2 or t<=0
            or room.get("printedAreaSquareMeters") or room.get("label") or room.get("labelSourceId")):
        return False
    ink = keyed(primitives,"id")
    ids,areas,rings = [],[],[]
    for z,a in zip(zones,anchors):
        f = a.get("floorFootprint")
        if not f or z["floorSourceId"]!=f["sourceId"] or z["polygon"]!=f["polygon"]:
            return False
        pts = list(map(point,z["polygon"]))
        shape = ink[z["floorSourceId"]]["shape"]
        label = a.get("labelSourceId"),a.get("label")
        if not a.get("label") and z.get("label"):
            label = footprint_label(a,poly,primitives)
        if (label!=(z.get("labelSourceId"),z.get("label"))
                or z["printedAreaSquareMeters"]!=a["areaSquareMeters"] or a["areaSquareMeters"]<=0
                or not z.get("areaSourceIds") or z["areaSourceIds"]!=a.get("areaSourceIds")
                or any(ink[k]["shape"]["kind"]!="text" for k in z["areaSourceIds"])
                or shape["kind"]!="polyline" or not shape["filled"] or not shape["closed"]
                or list(map(point,shape["points"])) not in (pts,pts+[pts[0]])
                or not 4<=len(pts)<=128 or not _simple(pts) or not inside(point(a["anchor"]),pts)
                or not all(inside(p,poly) for p in pts)):
            return False
        for l,r in _segments(pts):
            for u,v in _segments(poly):
                if (cross(subtract(l,u),subtract(v,u))*cross(subtract(r,u),subtract(v,u))<0
                        and cross(subtract(u,l),subtract(r,l))*cross(subtract(v,l),subtract(r,l))<0):
                    return False
        ids.extend(z["areaSourceIds"])
        areas.append(abs(signed_area(pts)))
        rings.append(pts)
    if (room.get("areaSourceIds")!=ids or len(set(ids))!=len(ids)
            or not .88<=sum(areas)/abs(signed_area(poly))<=1+EPS
            or not .98<=areas[0]/areas[1]*anchors[1]["areaSquareMeters"]/anchors[0]["areaSquareMeters"]<=1.02):
        return False
    a,b = rings
    eps = .001*t
    for x,y in _segments(a):
        if dist(x,y)<4*t or not any(max(dist(x,l),dist(y,r))<=eps
                                   for u,v in _segments(b) for l,r in ((u,v),(v,u))):
            continue
        d = _unit(x,y)
        length = dist(x,y)
        def tolerance(p):
            u = _dot(d,subtract(p,x))/length
            return eps*(1+min(1,max(-u,0,u-1)))
        if not any(all(s*cross(d,subtract(p,x))>=-tolerance(p) for p in a)
                   and all(s*cross(d,subtract(p,x))<=tolerance(p) for p in b) for s in (-1,1)):
            continue
        for w in observed:
            (l,u),(r,v) = [(_dot(d,subtract(p,x)),cross(d,subtract(p,x))) for p in pair(w)]
            if min(l,r)>=length-t or max(l,r)<=t or min(u,v)>t or max(u,v)<-t:
                continue
            if abs(v-u)<=abs(r-l)*.05:
                return False
            # A perpendicular cabinet terminating at a floor change does not
            # span that change. A crossing or longitudinal separator vetoes it.
            if min(u,v)<-eps and max(u,v)>eps and t<l-(r-l)*u/(v-u)<length-t:
                return False
        return True
    return False


def placement_rooms(page, annotations, primitives=(), explicit_scale_ids=(), observed=()):
    """Reconcile room rings, independent annotation anchors and ordered doorway sides."""
    report = page["placementRoomReconstruction"]
    rooms = keyed(report["rooms"], "id")
    doors = keyed((o for o in page["openings"] if o["kind"] == "Door"), "id")
    links = keyed(report["doorConnections"], "openingId")
    walls = keyed(page["barriers"], "wallId")
    graph = page["wallGraph"]
    nodes = keyed(graph["nodes"], "id")
    segments, portals = defaultdict(list), defaultdict(list)
    errors = []
    for edge in graph["edges"]:
        if edge.get("curve"):
            continue
        a, b = endpoints(nodes, edge)
        segments[tuple(sorted((a, b)))].append(edge)
        for key in edge["openingIds"]:
            portals[key].append((a, b))
    if (not report["requiresReview"] or page["readyForUnattendedPlacement"]
            or report["status"] != ("Review" if rooms else "NoResolvedRooms")):
        errors.append("room review missing or reconstruction withheld")
    if doors.keys() != links.keys():
        errors.append("door inventory")
    for boundary in report["uncertainBoundaries"]:
        if boundary.get("reason")=="UnresolvedInteriorPartitions":
            try:
                if not _unresolved_face(boundary,page["openings"],segments,keyed(primitives,"id"),annotations,
                                        framed=_framed_packet(page)):
                    errors.append("unproven unresolved interior")
            except (KeyError,ValueError,IndexError,TypeError):
                errors.append("invalid unresolved interior")
    errors.extend(measured_areas(report, annotations, primitives, explicit_scale_ids))
    polygons, tags = {}, Counter()
    for key, room in rooms.items():
        poly = list(map(point, room["polygon"]))
        polygons[key] = poly
        if not room["requiresReview"] or not _simple(poly):
            errors.append(f"{key} invalid ring or review")
            continue
        area, perimeter = abs(signed_area(poly)), sum(dist(*s) for s in _segments(poly))
        declared = room["areaDrawingUnitsSquared"]
        if not isfinite(declared) or abs(area-declared) > max(EPS, area * 1e-9):
            errors.append(f"{key} area")
        boundary = []
        for segment in _segments(poly):
            parts = segments[tuple(sorted(segment))]
            if not parts:
                errors.append(f"{key} missing graph segment")
            boundary.extend(parts)
        owners = {w for e in boundary for w in e["wallIds"]}
        openings = {o for e in boundary for o in e["openingIds"]}
        if not owners or owners != set(room["wallIds"]) or openings != set(room["openingIds"]):
            errors.append(f"{key} boundary evidence")
        widths = sorted(walls[w]["thickness"] for w in owners if walls[w]["thickness"] > 0.)
        if widths:
            width = widths[len(widths)//2]
            if area <= 4*width**2 or 2*area <= width*perimeter:
                errors.append(f"{key} sliver")
        anchors = [t for t in annotations if inside(point(t["anchor"]), poly)]
        if "floorZones" in room or room.get("roomBasis")=="SharedOpenFloor":
            try:
                if not widths or not doors.keys()&openings or not _shared_floor(room,poly,anchors,primitives,width,observed):
                    errors.append(f"{key} unverified floor seam")
            except (KeyError,IndexError,TypeError,ValueError,ZeroDivisionError):
                errors.append(f"{key} malformed shared floor")
            for tag in anchors:
                tags[point(tag["anchor"])] += 1
            continue
        if len(anchors) > 1 or (not anchors and (room.get("label") or not doors.keys() & openings)):
            errors.append(f"{key} ambiguous room")
        if anchors:
            tag = anchors[0]
            tags[point(tag["anchor"])] += 1
            expected = tag.get("labelSourceId"), tag.get("label")
            if room.get("labelBasis") == "UniqueTextRowInsideMeasuredFloor":
                expected = footprint_label(tag, poly, primitives)
            elif room.get("labelBasis") == "AlignedTextOnSourceAreaLayer":
                expected = net_floor_label(room, tag, report.get("sourceNetAreas", ()), primitives)
            if (expected != (room.get("labelSourceId"), room.get("label"))
                    or room.get("areaSourceIds") != tag.get("areaSourceIds")
                    or room.get("printedAreaSquareMeters") != tag["areaSquareMeters"]):
                errors.append(f"{key} annotation mismatch")
    if any(n > 1 for n in tags.values()):
        errors.append("shared room annotation")
    internal = {}
    for key, poly in polygons.items():
        # A stair, return, or open partition can carry a valid portal inside
        # a larger candidate. Report that ambiguity even if the ring is simple.
        ids = sorted(k for k, segments in portals.items() if k not in rooms[key]["openingIds"]
                     and any(inside(((a[0]+b[0])*.5, (a[1]+b[1])*.5), poly) for a, b in segments))
        if ids:
            internal[key] = ids
    checked = area_outliers(rooms)
    if any(room.get("areaConsistency") != checked.get(k) for k, room in rooms.items()):
        errors.append("room area consistency")
    # Probe every boundary on its interior side. A shared edge in opposite
    # directions is valid. A duplicate or nested face fails even without tags.
    for key, poly in polygons.items():
        t = 1e-6 if signed_area(poly) > 0 else -1e-6
        for a, b in _segments(poly):
            dx, dy = subtract(b, a)
            probe = (a[0]+b[0])*.5-dy*t, (a[1]+b[1])*.5+dx*t
            if inside(probe, poly) and any(other != key and inside(probe, ring)
                                           for other, ring in polygons.items()):
                errors.append(f"{key} overlapping rooms")
                break
    exterior = {o for ring in page["exteriorConnections"]["boundaryCandidates"]
                if ring["exteriorStatus"] in ("matches_existing_source_exterior_enclosure",
                                               "source_authored_exterior_wall_axis_cycle")
                for o in ring["openingIds"]}
    final=_final_exterior(page,polygons,nodes)
    if final is None:
        errors.append("unsupported final exterior")
        final={}
    exterior.update(final)
    for key in sorted(links.keys() & doors.keys()):
        record, door = links[key], doors[key]
        sides, status = record["sides"], record["status"]
        ids = [s["roomId"] for s in sides if s["kind"] == "Room"]
        outside = any(s["kind"] == "Exterior" for s in sides)
        if (not record["requiresReview"] or len(sides) != 2 or len(ids) != len(set(ids))
                or any(s["kind"] not in {"Room", "Exterior", "PossibleVoid", "Unresolved"} for s in sides)
                or ids != record["roomIds"] or set(ids)-rooms.keys() or outside and key not in exterior):
            errors.append(f"{key} invalid room incidence")
            continue
        expected = ("BetweenRooms" if len(ids) == 2 else "RoomToExterior" if ids and outside
                    else "OneSided" if ids else "Unresolved" if portals[key] else "NoSupportedThreshold")
        if status != expected or ids and not portals[key]:
            errors.append(f"{key} unsupported door")
        if key in final and len(ids)==1:
            rid,i=final[key]
            if rid!=ids[0] or sides[i]["kind"]!="Exterior" or status!="RoomToExterior":
                errors.append(f"{key} incorrect exterior side")
        start, end = pair(door.get("placementThreshold") or door)
        for a, b in portals[key]:
            if _dot(subtract(b, a), subtract(end, start)) < 0.:
                a, b = b, a
            dx, dy = subtract(b, a)
            for side, sign in zip(sides, (1., -1.)):
                if side["kind"] == "Room":
                    rid = side["roomId"]
                    probe = ((a[0]+b[0])*.5 - sign*dy*1e-5, (a[1]+b[1])*.5 + sign*dx*1e-5)
                    if key not in rooms[rid]["openingIds"] or not inside(probe, polygons[rid]):
                        errors.append(f"{key} wrong side for {rid}")
    return dict(status=report["status"], count=len(rooms), annotations=len(annotations),
                matchedAnchors=len(tags), doorStatuses=dict(Counter(r["status"] for r in links.values())),
                adjacency={k: dict(status=r["status"], roomIds=r["roomIds"]) for k, r in links.items()},
                labels={k: r.get("label") for k, r in rooms.items()},
                uncertain=dict(Counter(u["reason"] for u in report["uncertainBoundaries"])),
                uncertainAnnotations=sum(u["annotationCount"] for u in report["uncertainBoundaries"]),
                withLabels=sum(bool(r.get("label")) for r in rooms.values()),
                internalPortalReview=internal,
                areaChecks=len(checked), areaOutliers=[k for k, v in checked.items() if v == "ReviewAreaOutlier"],
                excludedSlivers=report.get("excludedSliverCount"), errors=errors)


def finish_contact(segment, source, stem, host, barriers, ink, tiles):
    """Prove the stem cap, all facade layers and a full-depth host at the junction."""
    if len(set(source)) != len(source) or set(source)-tiles.keys()-ink.keys():
        return False
    tip, target = segment
    depth = dist(tip,target)
    width = barriers[stem["wallId"]]["thickness"]
    stock = barriers[host["wallId"]]["thickness"]
    face, half, eps = depth-stock/2, width/2, max(stock,width)*.00002
    if min(face,half,stock) <= eps:
        return False
    axis = _unit(tip,target)
    def xy(p):
        v = subtract(point(p),tip)
        return cross(axis,v), _dot(axis,v)
    def full(a,b):
        return (abs(a[1]-b[1]) <= eps and min(a[0],b[0]) <= -half+eps
                and max(a[0],b[0]) >= half-eps)
    def covers(t, low, high):
        corners = [xy(p) for p in t["outline"]]
        x = [p[0] for p in corners]
        return (len(x)==4 and min(x) <= -half+eps and max(x) >= half-eps
                and abs(dist((0,0),point(t["across"]))-(high-low)) <= eps
                and all(any(dist((u,v),p) <= eps for p in corners)
                        for u in (min(x),max(x)) for v in (low,high)))
    if (not any(tip in pair(span) for span in barriers[stem["wallId"]]["spans"])
            or not any(full(*map(xy,pair(span))) and abs(xy(span["start"])[1]-depth) <= EPS
                       for span in barriers[host["wallId"]]["spans"])):
        return False
    support = host["decision"]["supportSourceIds"]
    patterns = [k for k in source if k in tiles]
    cores = [k for k in patterns if k in support and covers(tiles[k],face,face+stock)]
    if len(cores) != 1 or len(patterns) != 2:
        return False
    layer = tiles[cores[0]]["layer"]
    service = next(k for k in patterns if k != cores[0])
    if not layer or tiles[service]["layer"] != layer:
        return False
    strokes = [(k,ink[k].get("layer"),*map(xy,pair(ink[k]["shape"]))) for k in source
               if k in ink and ink[k]["shape"]["kind"] == "line"]
    ends = []
    for side in (-half,half):
        rails = [(l,max(a[1],b[1])) for k,l,a,b in strokes if k in stem["sourceIds"]
                 and max(abs(a[0]-side),abs(b[0]-side)) <= eps and min(a[1],b[1]) < -eps]
        if len(rails) != 1:
            return False
        ends.extend(rails)
    (inner,cap),(other,last) = ends
    if not inner or inner != other or inner == layer or abs(cap-last)>eps:
        return False
    cap_ink = [tuple(sorted((a[0],b[0]))) for _,l,a,b in strokes if l==inner
               and max(abs(a[1]-cap),abs(b[1]-cap)) <= eps and max(abs(a[0]),abs(b[0])) <= half+eps]
    if abs(interval_union(cap_ink)-width) > 2*eps:
        return False
    outer = [(k,a,b) for k,l,a,b in strokes if l == layer]
    rails = [(a[1],k) for k,a,b in outer if full(a,b)]
    if not any(k in host["sourceIds"] and abs(y-face)<=eps for y,k in rails):
        return False
    levels = []
    for y,k in sorted(rails):
        if not levels or y-levels[-1] > eps:
            levels.append(y)
    if len(levels) not in (3,4) or abs(levels[0]) > eps or abs(levels[-1]-face)>eps:
        return False
    start, low = levels[1],levels[-2]
    if start <= eps or max(start,low-start) > (face-low)/2 or abs(cap-(low if len(levels)==4 else 0))>eps:
        return False
    if len(levels) == 4:
        hatches = [sorted([a,b],key=lambda p:p[1]) for _,a,b in outer if abs(a[0]-b[0])>eps
                   and max(abs(a[0]),abs(b[0])) <= half+eps
                   and max(abs(min(a[1],b[1])-start),abs(max(a[1],b[1])-low)) <= eps]
        if not any(abs(a[0]-c[0]) > (low-start)*.5 and abs(cross(_unit(a,b),_unit(c,d))) < .005
                   for a,b in hatches for c,d in hatches):
            return False
    # Either an exact finite tile covers this layer or the PDF flattened a
    # complete repeat. Compare vectors and locations, not just stroke count.
    tile = tiles[service]
    if service in support and covers(tile,low,face):
        return True
    if not tile.get("repeat") or not tile.get("strokes"):
        return False
    across, pitch = (dist((0,0),point(tile[k])) for k in ("across","repeat"))
    if not 6 <= len(tile["strokes"]) <= 128 or abs(across-(face-low)) > eps or not eps < pitch <= width:
        return False
    marks = [(a,b) for _,a,b in outer if min(a[1],b[1]) >= low-eps and max(a[1],b[1]) <= face+eps
             and abs(a[1]-b[1])>eps and max(abs(a[0]),abs(b[0]))<=half+eps]
    if len(marks) != len(tile["strokes"]):
        return False
    for u,v in ((low,across),(face,-across)):
        for dx in (pitch,-pitch):
            start = min(p[0] for segment in marks for p in segment)
            origin = start if dx>0 else start+pitch
            def aligned(p):
                x,y = point(p)
                return origin+x*dx, u+y*v
            if all(any(max(dist(aligned(a),c),dist(aligned(b),d)) < across*.0002
                       for s in marks for c,d in (s,s[::-1])) for a,b in tile["strokes"]):
                return True
    return False


def new_finish_errors(old,new,raw):
    def exterior_links(page):
        graph = page["wallGraph"]
        nodes = keyed(graph["nodes"],"id")
        for e in graph["edges"]:
            if e.get("connectionKind") == "SourceBackedLiningContact":
                yield (tuple(e["materialWallIds"]),endpoints(nodes,e),tuple(e.get("sourceIds",[]))),e
    prior = {key for key,_ in exterior_links(old)}
    walls = keyed(new["walls"],"wallId")
    barriers = keyed(new["barriers"],"wallId")
    tiles = keyed(raw.get("materialTiles",[]),"id")
    ink = keyed(raw["primitives"],"id")
    errors = []
    for key,e in exterior_links(new):
        ids,segment,source = key
        if key in prior or len(ids)!=2 or set(ids)-barriers.keys():
            continue
        stem,host = map(walls.get,ids)
        if host["decision"]["reason"] == "source_bounded_exterior_core" and not finish_contact(
                segment,source,stem,host,barriers,ink,tiles):
            errors.append(f'{e["connectionId"]} unproven exterior finish contact')
    return errors


def parallel_profile(patch, vertical, ascending, depth, reference=None):
    """Each full column must pass, including room, core and pen at the outside."""
    x,y,u,v = patch["bounds"]
    w,h = u-x,v-y
    luma,neutral = patch["luma"],patch["neutralInk"]
    extent = h if vertical else w
    margin = 2 if reference is None else 0
    if (not 10 <= depth <= 48 or (w if vertical else h)!=depth+margin or extent<3*depth
            or (reference is not None and len(reference)!=depth)
            or len(luma)!=w*h or len(neutral)!=w*h
            or any(type(l) is not int or not 0<=l<=255 for l in luma)
            or any(type(t) is not bool for t in neutral)):
        return False
    for t in range(extent):
        column = [t*w+i if vertical else i*w+t for i in range(depth+margin)]
        if not ascending:
            column.reverse()
        body = [luma[k] for k in column[margin:]]
        if reference is None:
            room = luma[column[0]]
            if room<192 or room-min(body[:3])<50:
                return False
        elif any(abs(a-b)>12 for a,b in zip(body,reference)):
            return False
        if (not all(neutral[k] for k in column[margin:]) or max(body)>=174
                or min(body[-4:])>100 or min(body[:3])>155
                or 3*sum(val>=104 for val in body[2:-3])<2*(depth-5)):
            return False
    return True


def parallel_strips(page, raw):
    """Reconstruct finite masks from opposing raster bands, floor tags and strip samples."""
    info = raw.get("pdfInput") or {}
    records = info.get("rasterParallelStrips",[])
    walls = [w for w in page["walls"] if w["decision"]["reason"]=="source_bounded_parallel_strip"]
    if not (walls or records):
        return []
    bands = info.get("bands",[])
    if (not records or len(records)>64 or info.get("analysisRevision")!=2 or info.get("route")!="mixed"
            or info.get("threshold")!=174 or not 0 < info.get("renderWidth",0) <= 32768
            or not 0 < info.get("renderHeight",0) <= 32768):
        return ["invalid mixed strip inventory"]
    sx,sy = raw["width"]/info["renderWidth"],raw["height"]/info["renderHeight"]
    ink = keyed(raw["primitives"],"id")
    seen = defaultdict(list)
    pair_ids = {t[k] for t in records for k in ("bandIndex","oppositeIndex")}
    if len(pair_ids)!=2 or any(type(i) is not int or not 0<=i<len(bands) for i in pair_ids):
        return ["invalid opposed faces"]
    i,j = sorted(pair_ids)
    v = bands[i]["start"]["x"]==bands[i]["end"]["x"]
    unit = sx if v else sy
    def orient(p):
        p = point(p)
        return p[::-1] if v else p
    widths = [bands[k]["thickness"] for k in pair_ids]
    width = min(widths)
    levels = {k:orient(bands[k]["start"])[1] for k in pair_ids}
    top,bottom = sorted(pair_ids,key=levels.get)
    gap = levels[bottom]-levels[top]
    lo = max(orient(bands[k]["start"])[0] for k in pair_ids)
    hi = min(orient(bands[k]["end"])[0] for k in pair_ids)
    if (gap<18*width or hi-lo<6*width or max(widths)>1.33*width
            or abs(bands[i]["meanLuma"]-bands[j]["meanLuma"])>14):
        return ["inconsistent opposed geometry"]
    rail_ids = [k for t in pair_ids for k in bands[t]["faceSourceIds"]]
    if len(set(rail_ids))!=4 or set(rail_ids)-ink.keys():
        return ["non-independent opposed faces"]
    for k in pair_ids:
        band = bands[k]
        if (band.get("hatch") or not 10<=band["widthPixels"]<=48 or band["darkFraction"]<.97
                or not 105<=band["meanLuma"]<=170 or min(band["boundaryCoverage"])<.96
                or abs(band["widthPixels"]*unit-band["thickness"])>EPS
                or dist(*pair(band))<7*band["thickness"]):
            return ["weak opposed band"]
        sides = set()
        for rail in band["faceSourceIds"]:
            shape = ink[rail]["shape"]
            if shape["kind"]!="line" or rail not in info["rasterSourceIds"]:
                return ["unproven band face"]
            (x,y),(u,z) = map(orient,pair(shape))
            if (abs(y-z)>EPS or abs(abs(y-levels[k])*2-band["thickness"])>EPS
                    or min(x,u)>lo+EPS or max(x,u)<hi-EPS):
                return ["displaced band face"]
            sides.add(y>levels[k])
        if len(sides)!=2:
            return ["duplicate band face"]
    tags = [[],[]]
    for t in raw["roomAnnotations"]:
        x,y = orient(t["anchor"])
        ids = [t.get("labelSourceId"),*t["areaSourceIds"]]
        if (not ids[0] or len(ids)<2 or set(ids)-ink.keys() or t["areaSquareMeters"]<4
                or not levels[top]+.15*gap<=y<=levels[bottom]-.15*gap
                or any(ink[k]["shape"]["kind"]!="text" for k in ids)):
            continue
        if lo-2*gap<x<lo or hi<x<hi+2*gap:
            tags[int(x>hi)].append(ids)
    if not all(tags):
        return ["missing flanking labels"]
    evidence = [set(rail_ids+a+b) for a in tags[0] for b in tags[1]]
    proven,reference = [],{}
    full_length = Counter()
    depth = total = 0
    for row in records:
        k = row["bandIndex"]
        patch = row["patch"]
        x,y,u,z = patch["bounds"]
        if (row["oppositeIndex"]==k or not 0<=x<u<=info["renderWidth"] or not 0<=y<z<=info["renderHeight"]):
            return ["invalid strip patch"]
        (start,a),(end,b) = orient((x,y)),orient((u,z))
        body_only = row.get("bodyOnly",False)
        if type(body_only) is not bool:
            return ["invalid strip margin"]
        margin = 0 if body_only else 2
        actual = b-a-margin
        near = a+margin if k==bottom else b-margin
        expected = (levels[k]+(.5 if k==top else -.5)*bands[k]["thickness"])/unit
        if ((depth and depth!=actual) or abs(near-expected)>.01 or actual*unit>width+EPS
                or not 10<=actual<=48
                or any(max(start,r)<min(end,t) for r,t in seen[k])):
            return ["unsupported raster strip"]
        depth = actual
        total += len(patch["luma"])
        seen[k].append((start,end))
        if body_only:
            if k not in reference or not parallel_profile(patch,v,k==bottom,depth,reference[k]):
                return ["masked margin lacks matching full profile"]
        else:
            if not parallel_profile(patch,v,k==bottom,depth):
                return ["unproven dark raster profile"]
            full_length[k] += end-start
            r,t = [orient(pt)[0]/(sy if v else sx) for pt in pair(bands[k])]
            if k not in reference and min(end,t)-max(start,r)>=3*depth-EPS:
                rows = [patch["luma"][i:i+u-x] for i in range(0,len(patch["luma"]),u-x)]
                if v:
                    rows = list(zip(*rows))
                if k==top:
                    rows.reverse()
                reference[k] = [sorted(col)[len(col)//2] for col in rows[2:]]
        mid = near+depth*(.5 if k==bottom else -.5)
        points = tuple((mid*sx,t*sy) if v else (t*sx,mid*sy) for t in (start,end))
        images = set()
        for key in info["sourceImageIds"]:
            shape = ink[key]["shape"]
            if shape["kind"]=="image":
                x0,y0 = point(shape["min"])
                x1,y1 = point(shape["max"])
                if max(x0,x*sx)<min(x1,u*sx) and max(y0,y*sy)<min(y1,z*sy):
                    images.add(key)
        if not images:
            return ["strip outside source imagery"]
        proven.append((points,images))
    if total>256000 or set(reference)!=pair_ids or min(full_length[k] for k in pair_ids)<20*depth:
        return ["insufficient strip support"]
    solids,_ = placed_material(page)
    barriers = keyed(page["barriers"],"wallId")
    stock = keyed(raw["walls"],"id")
    for wall in walls:
        key = wall["wallId"]
        span = pair(wall["centerLine"])
        sources = set(wall["sourceIds"])
        decision = wall["decision"]
        if ((span,sources) not in proven or set(decision["supportSourceIds"]) not in evidence
                or key not in barriers or key not in stock or stock[key]["body"]!="ParallelFaces"
                or pair(stock[key])!=span or set(stock[key]["sourceIds"])!=sources
                or len(barriers[key]["spans"])!=1 or pair(barriers[key]["spans"][0])!=span
                or abs(barriers[key]["thickness"]-depth*unit)>EPS
                or abs(stock[key]["thickness"]-depth*unit)>EPS or wall["openingIntervals"]
                or coverage(bar(*span,depth*unit),solids)["excessStackedArea"]>EPS):
            return [f"{key} unproven or duplicated strip"]
        proven.remove((span,sources))
    return []


def audit_page(old, new, raw, old_raw=None):
    before = selected_graph(old, measured=False, raw=old_raw)
    after = selected_graph(new, raw=raw)
    after["errors"].extend(new_finish_errors(old,new,raw))
    after["errors"].extend(parallel_strips(new,raw))
    openings = hosted_openings(new, old, raw)
    rooms = placement_rooms(new, raw["roomAnnotations"], raw["primitives"], raw.get("calibrationSourceIds", ()),
                            raw.get("walls", ()))
    return dict(before=before, after=after, openings=openings, rooms=rooms,
                passed=not any((after["errors"], after["mismatches"], after["missing"],
                                openings["lostHosts"], openings["errors"], rooms["errors"])))


def audit_capture(capture):
    """Verify both exports and all repeat digests without opening any drawings."""
    cases = read_json(capture / "capture.json")["inputs"]
    if not cases:
        raise ValueError("empty capture inventory")
    replay, roles = replay_binding(capture, cases={
        name: dict(sourceSha256=item["sha256"]) for name, item in cases.items()})
    results = {}
    for name in cases:
        def inventory(role):
            path = capture / "round-01" / name / role / "placement.json"
            packet = read_bound(path, replay["hashes"][f"{name}/{role}"]["placement.json"])
            return {k: (v["width"], v["height"]) for k, v in keyed(packet["pages"], "pageNumber").items()}

        pages = inventory("candidate")
        if not pages or pages != inventory(roles[0]):
            raise ValueError(f"{name} has missing or mismatched page frames")
        a, b = [list(page_exports(capture, replay, name, role, pages)) for role in roles]
        results[name] = {str(number): audit_page(old, new, raw, old_raw)
                         for (number, old_raw, old, _), (_, raw, new, _) in zip(a, b, strict=True)}
    return dict(schema="openplantrace.qa.placement-checks.v1", rounds=replay["rounds"],
                baselineScannerSha256=replay["baselineScannerSha256"],
                placementSha256={key: files["placement.json"] for key, files in replay["hashes"].items()},
                candidateScannerSha256=replay["scannerSha256"], cases=results,
                passed=all(page["passed"] for case in results.values() for page in case.values()))


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    report = audit_capture(args.capture)
    write_report(args.output, report)
    print(f"Checked {len(report['cases'])} cases across {report['rounds']} rounds.")
    raise SystemExit(0 if report["passed"] else 1)
