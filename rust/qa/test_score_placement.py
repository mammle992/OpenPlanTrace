"""Synthetic exports exercise graph, portal and room checks independently."""
from copy import deepcopy
import unittest

from score_placement import (area_outliers, check_axis, dimension_scale, footprint_label, hosted_openings,
                             frame_axis_links, _glazing_pane, _glazing_receipt, _splayed_return,
                             _final_exterior, _recessed_terminals, _shared_floor, _unresolved_face,
                             finish_contact, measured_areas, offset_area, parallel_strips,
                             placement_rooms, raster_frame, raster_windows, raster_symbols,
                             net_floor_label, selected_graph, signed_return, STOCK, FRAMED, GLAZING, RETURN, BATT)


def packet():
    points = [(0, 0), (3, 0), (7, 0), (10, 0), (10, 8), (0, 8)]
    nodes = [dict(id=str(i), position=p, degree=2, wallIds=[]) for i, p in enumerate(points)]
    edges, barriers, walls, proof = [], [], [], []
    for i, (a, b) in enumerate(zip(points, points[1:] + points[:1])):
        j = (i + 1) % len(points)
        edge = dict(startNodeId=str(i), endNodeId=str(j), wallIds=[], openingIds=[],
                    contributesWallMaterial=i != 1)
        if i == 1:
            edge.update(openingIds=["door"], connectionId="portal", connectionKind="DoorThreshold")
            proof.append(dict(edge, id="portal", wallIds=["w2", "w0"], sourceIds=["ink"],
                              evidence=STOCK, kind="DoorThreshold", addsWallMaterial=False))
        else:
            owner = f"w{i}"
            edge["wallIds"].append(owner)
            for n in (i, j):
                nodes[n]["wallIds"].append(owner)
            proof.append(dict(edge, id=owner, kind="Wall"))
            span = dict(start=a, end=b)
            barriers.append(dict(wallId=owner, requiresReview=False, thicknessKnown=True,
                                 thickness=1., spans=[span]))
            walls.append(dict(wallId=owner, centerLine=span, openingIntervals=[], decision=dict(status="Ready")))
        edges.append(edge)
    ids = [w["wallId"] for w in walls]
    room = dict(id="room", requiresReview=True, polygon=points, wallIds=ids,
                areaDrawingUnitsSquared=80., openingIds=["door"])
    link = dict(openingId="door", requiresReview=True, status="OneSided", roomIds=["room"],
                sides=[dict(kind="Room", roomId="room"), dict(kind="Unresolved")])
    rooms = dict(rooms=[room], doorConnections=[link], status="Review", requiresReview=True,
                 uncertainBoundaries=[])
    opening = dict(id="door", kind="Door", start=[3.1, .1], end=[6.9, .1], sourceIds=["ink"],
                   placementHostWallIds=["w0", "w2"], placementThreshold=dict(start=points[1], end=points[2]))
    return dict(wallGraph=dict(nodes=nodes, edges=edges), barriers=barriers, walls=walls,
                wallSets=dict(readyWallIds=ids), openings=[opening], readyForUnattendedPlacement=False,
                placementRoomReconstruction=rooms, exteriorConnections=dict(
                    nodes=deepcopy(nodes), edges=proof, boundaryCandidates=[]))


def corner_windows():
    points = [(-4, 0), (-3, 0), (-.25, 0), (0, 0), (0, -.25), (0, -3), (0, -4)]
    nodes = [dict(id=str(i), position=p) for i, p in enumerate(points)]
    openings, solids, proof, links = [], [], [], []
    for key, host, seq in (("wide", "left", [0, 1, 2, 3]), ("tall", "bottom", [6, 5, 4, 3])):
        a, b, c, d = seq
        solids.append(dict(wallId=host, thickness=1., thicknessKnown=True,
                           spans=[dict(start=points[a], end=points[b])]))
        threshold = dict(start=points[b], end=points[c])
        openings.append(dict(id=key, kind="Window", evidence="AuthoredExteriorBattWindow",
                             placementHostWallIds=[host], sourceIds=[key], placementThreshold=threshold, **threshold))
        for u, v, kind, evidence in [(a, b, "Wall", "body"), (b, c, "WindowThreshold", GLAZING),
                                     (c, d, "WindowCornerContact", RETURN)]:
            solid = kind == "Wall"
            edge = dict(id=host+kind, startNodeId=str(u), endNodeId=str(v), kind=kind, evidence=evidence,
                        wallIds=[host], openingIds=[] if solid else [key], sourceIds=[key],
                        addsWallMaterial=False, contributesWallMaterial=solid)
            proof.append(edge)
            links.append(dict(connectionId=edge["id"], connectionKind=kind, startNodeId=str(u), endNodeId=str(v),
                              wallIds=[host] if solid else [], materialWallIds=[host], contributesWallMaterial=solid,
                              openingIds=[key] if kind == "WindowThreshold" else []))
    return dict(wallGraph=dict(nodes=deepcopy(nodes), edges=links), barriers=solids, openings=openings,
                exteriorConnections=dict(nodes=nodes, edges=proof))


def painted_tee():
    points = [(0, 0), (0, 2), (0, 4), (-5, 4), (5, 4)]
    owners = [["stem"], ["stem"], ["host"], ["host"], ["host"]]
    nodes = [dict(id=str(i), position=p, degree=d, wallIds=w)
             for i, (p, d, w) in enumerate(zip(points, [1, 2, 3, 1, 1], owners))]
    edges = [dict(startNodeId=a, endNodeId=b, wallIds=[w], openingIds=[], contributesWallMaterial=True)
             for a, b, w in [("0", "1", "stem"), ("3", "2", "host"), ("2", "4", "host")]]
    edges.append(dict(startNodeId="1", endNodeId="2", wallIds=[], openingIds=[],
                      connectionKind="SourceBackedPaintContact", connectionId="paint",
                      contributesWallMaterial=False, materialWallIds=["stem", "host"],
                      sourceIds=["s", "h", "lower", "upper"]))
    walls, barriers = [], []
    for w, source, a, b, t in [("stem", "s", 0, 1, 1.), ("host", "h", 3, 4, 2.)]:
        span = dict(start=points[a], end=points[b])
        barriers.append(dict(wallId=w, requiresReview=False, thickness=t, spans=[span]))
        walls.append(dict(wallId=w, centerLine=span, body="FilledBody", openingIntervals=[],
                          decision=dict(wallId=w, status="Ready", supportSourceIds=["lower", "upper"]),
                          sourceIds=[source]))

    def band(key, left, right, low, high):
        polygon = [(left, low), (right, low), (right, high), (left, high)]
        return dict(id=key, layer="walls", shape=dict(kind="polyline", points=polygon, closed=True, filled=True))

    raw = dict(placementPaintIds=["s", "h", "lower", "upper"], exteriorConnections=dict(nodes=[], edges=[]),
               walls=[dict(w["centerLine"], id=w["wallId"], thickness=b["thickness"],
                           body=w["body"], sourceIds=list(w["sourceIds"])) for w, b in zip(walls, barriers)],
               placementDecisions=[deepcopy(w["decision"]) for w in walls],
               primitives=[band("s", -.5, .5, 0., 2.), band("h", -5., 5., 3., 5.),
                           band("lower", -.5, .5, 2., 2.5), band("upper", -4., 4., 2.5, 3.)])
    page = dict(wallGraph=dict(nodes=nodes, edges=edges), barriers=barriers, walls=walls,
                wallSets=dict(readyWallIds=["stem", "host"]), openings=[],
                exteriorConnections=dict(nodes=[], edges=[]))
    return page, raw


def short_swing():
    page = packet()
    page["exteriorConnections"] = dict(nodes=[], edges=[])
    page["wallGraph"]["edges"][1].update(materialWallIds=["w0", "w2"])
    door = page["openings"][0]
    door.update(evidence="AuthoredShortSwingDoor", operation="Hinged", start=(3.1, 0), end=(6.9, 0),
                swingObservations=[dict(arcSourceId="arc")], sourceIds=["arc", "left", "right"])
    old = dict(door, placementHostWallIds=[])
    del old["placementThreshold"]
    raw = dict(walls=[], placementDecisions=[], placementPaintIds=[], openings=[deepcopy(old)],
               primitives=[dict(id="arc", layer="walls", shape=dict(kind="arc"))])
    for i, cap, jamb, end in ((0, "left", 3, 0), (1, "right", 7, 10)):
        wall, barrier = page["walls"][i], page["barriers"][i]
        key = wall["wallId"]
        ids = [cap, key]
        span = dict(start=(jamb, 0), end=(end, 0))
        barrier.update(spans=[span], thickness=.8, sourceIds=ids)
        decision = dict(wallId=key, reason="source_bounded_grouped_frame", status="Ready",
                        openingIds=["door"], supportSourceIds=ids)
        wall.update(centerLine=span, decision=decision, body="FilledBody", sourceIds=ids)
        raw["walls"].append(dict(span, id=key, thickness=.8, body="FilledBody", sourceIds=ids))
        raw["placementDecisions"].append(deepcopy(decision))
        raw["placementPaintIds"].append(key)
        raw["primitives"].append(dict(id=cap, layer="walls", strokeWidth=.1,
                                     shape=dict(kind="line", start=(jamb, -.4), end=(jamb, .4))))
        raw["primitives"].append(dict(id=key, layer="walls", shape=dict(
            kind="polyline", filled=True, closed=True,
            points=[(jamb, -.4), (end, -.4), (end, .4), (jamb, .4)])))
    return page, dict(openings=[old]), raw


def split_pocket(glazed=False):
    pts = [(-3, 0), (0, 0), (10, 0), (10, -1.5), (10, 1.5), (18, -1.5), (18, 1.5), (18, 0), (20, 0)]
    nodes = [dict(id=str(i), position=p, degree=0, wallIds=[]) for i, p in enumerate(pts)]
    edges, walls, bars, stock, choices = [], [], [], [], []
    profiles = {"stop": [(-3, -2), (0, -2), (0, 2), (-3, 2)],
                "paint": [(10, -2), (20, -2), (20, 2), (10, 2), (10, 1), (18, 1), (18, -1), (10, -1)]}
    strokes = {"s": ((-3, -2), (0, -2)), "t": ((-3, 2), (0, 2)),
               "u": ((10, -2), (20, -2)), "v": ((10, -1), (18, -1)),
               "w": ((10, 2), (20, 2)), "x": ((10, 1), (18, 1)),
               "y": ((18, -1), (18, 1)), "z": ((20, -2), (20, 2))}
    src = {"S": ["s", "t"], "L": ["u", "v"], "R": ["w", "x"], "B": ["y", "z"]} if glazed else {
        "S": ["stop"], "L": ["paint", "v"], "R": ["paint", "x"], "B": ["paint"]}
    ink = [dict(id=k, shape=dict(kind="polyline", closed=True, filled=True, points=v)) for k, v in profiles.items()]
    ink.extend(dict(id=k, shape=dict(kind="line", start=a, end=b)) for k, (a, b) in strokes.items())
    ink.append(dict(id="note", shape=dict(kind="text")))
    hosts = ["S", "L", "R"]
    door = dict(id="d", kind="Door", operation="Sliding", start=pts[1], end=pts[2],
                evidence="SignedGlazedPocketDoor" if glazed else "AuthoredPocketSlidingDoor",
                sourceIds=["note", "v", "x"] if glazed else ["paint", "v", "x"])

    def add(a, b, owners, **extra):
        edges.append(dict(startNodeId=str(a), endNodeId=str(b), wallIds=owners,
                          contributesWallMaterial=bool(owners), **extra))
        for i in (a, b):
            nodes[i]["degree"] += 1
            nodes[i]["wallIds"].extend(owners)

    for k, i, j, thickness in [("S", 0, 1, 4), ("L", 3, 5, 1), ("R", 4, 6, 1), ("B", 7, 8, 4)]:
        add(i, j, [k], openingIds=[])
        span = dict(start=pts[i], end=pts[j])
        stock.append(dict(id=k, thickness=thickness, sourceIds=src[k], **span))
        choices.append(dict(wallId=k, status="Ready", reason="source_bounded_sliding_frame",
                            openingIds=["d"], supportWallIds=["S"] if glazed else ["S", "B"],
                            supportSourceIds=src[k]))
        bars.append(dict(wallId=k, thickness=thickness, requiresReview=False, sourceIds=src[k],
                         spans=[span], thicknessKnown=True))
        walls.append(dict(wallId=k, centerLine=span, openingIntervals=[], sourceIds=src[k], decision=choices[-1]))
    add(1, 2, [], connectionId="portal", connectionKind="DoorThreshold", openingIds=["d"],
        materialWallIds=hosts, sourceIds=door["sourceIds"])
    for k, i, j in [("L", 3, 5), ("R", 4, 6)]:
        add(2, i, [], connectionId="mouth"+k, connectionKind="PocketJambContact", openingIds=[],
            materialWallIds=[k], sourceIds=src[k])
        add(7, j, [], connectionId="back"+k, connectionKind="PocketJambContact", openingIds=[],
            materialWallIds=[k, "B"], sourceIds=src["B"])
    page = dict(wallGraph=dict(nodes=nodes, edges=edges), walls=walls, barriers=bars,
                wallSets=dict(readyWallIds=list(src)), exteriorConnections=dict(nodes=[], edges=[]),
                openings=[dict(door, placementHostWallIds=hosts, placementThreshold=dict(start=pts[1], end=pts[2]))])
    return page, dict(openings=[dict(door, placementHostWallIds=[])]), deepcopy(dict(
        primitives=ink, walls=stock, placementDecisions=choices, openings=[door]))



def framed_contacts(window=False, tee=False):
    """Two surveyed wall ends. Link them only through a measured hub or casing."""
    page = dict(wallGraph=dict(nodes=[],edges=[]), exteriorConnections=dict(nodes=[],edges=[]),
                walls=[], barriers=[], wallSets=dict(readyWallIds=[]), openings=[])
    raw = dict(pageNumber=1, primitives=[], walls=[], placementDecisions=[], openings=[])
    nodes,edges = page["wallGraph"].values()

    def path(role, *pts):
        key = f"pdf:path:{len(raw['primitives']) + 1}"
        shape = (dict(kind="line", start=pts[0], end=pts[1]) if len(pts) == 2 else
                 dict(kind="polyline", points=pts, filled=False, closed=False))
        raw["primitives"].append(dict(id=key, layer="Unit|A-"+role, strokeWidth=.25, shape=shape))
        return key

    def flank(tail, tip, ids, supports):
        name = f"stud-return:1:{len(raw['walls']) + 1}"
        start,end = f"tail-{name}", f"tip-{name}"
        page["wallSets"]["readyWallIds"].append(name)
        nodes.extend([dict(id=k, position=p, degree=d, wallIds=[name])
                      for k,p,d in ((start,tail,1),(end,tip,2))])
        edges.append(dict(startNodeId=start,endNodeId=end,wallIds=[name],
                          openingIds=[],contributesWallMaterial=True))
        span = dict(start=tail,end=tip)
        decision = dict(wallId=name, status="Ready", reason="source_bounded_stud_return",
                        supportSourceIds=supports)
        raw["placementDecisions"].append(deepcopy(decision))
        raw["walls"].append(dict(id=name,**span,body="ParallelFaces",sourceIds=ids,thickness=10.))
        page["barriers"].append(dict(wallId=name,thickness=10.,thicknessKnown=True,
                                     spans=[span],requiresReview=False,sourceIds=ids))
        page["walls"].append(dict(wallId=name,thickness=10.,body="ParallelFaces",decision=decision,
                                  spans=[span],centerLine=span,openingIntervals=[],sourceIds=ids))

    if window:
        outer = [path("Wall",(-60,y),(100,y)) for y in (-5,5)]
        raw["walls"].append(dict(id="original", sourceIds=outer, body="ParallelFaces",
                                 start=(-60,0), end=(100,0), thickness=10.))
        caps, casings = [], []
        for tip,tail,lip in [(0,-60,3),(40,100,37)]:
            cap = path("Stud",(tip,-3.5),(tip,3.5))
            caps.append(cap)
            casings.append(path("Window",(tip,-3.5),(lip,-3.5),(lip,3.5),(tip,3.5),(tip,-3.5)))
            studs = [path("Stud",(tail,y),(tip,y)) for y in (-3.5,3.5)]
            flank((tail,0),(tip,0),outer+studs,[cap])
        rails = sorted(path("Window",(3,y),(37,y)) for y in (-3.5,-1,1,3.5))
        op = dict(id="unit",kind="Window",start=(0,0),end=(40,0),evidence="ExplicitWindowFrame",
                  sourceIds=rails+casings+caps,requiresReview=True,hostWallId="original",hostWallIds=["original"])
        raw["openings"] = [deepcopy(op)]
        owners = page["wallSets"]["readyWallIds"]
        page["openings"].append(dict(**op,placementHostWallIds=owners[:],
                                     placementThreshold=dict(start=(0,0),end=(40,0))))
        edges.append(dict(startNodeId="tip-"+owners[0],endNodeId="tip-"+owners[1],wallIds=[],
                          openingIds=["unit"],materialWallIds=owners[:],connectionKind="WindowThreshold",
                          connectionId="measured-frame:unit",contributesWallMaterial=False))
    else:
        rail = lambda y: "Wall" if abs(y)==5 else "Stud"
        backing = [path(rail(y),(-60,y),(60 if tee else -y,y)) for y in (-5,-3.5)]
        layer = [path(rail(y),(-60,y),(-y,y)) for y in (3.5,5)]
        post = [path(rail(x),(x,60),(x,abs(x) if tee else -x)) for x in (-5,-3.5,3.5,5)]
        flank((-60,0),(-5,0),backing+layer,post[:2])
        flank((0,60),(0,5),post,[])
        if tee:
            flank((60,0),(5,0),backing+[path(rail(y),(60,y),(y,y)) for y in (3.5,5)],post[2:])
        owners = page["wallSets"]["readyWallIds"]
        nodes.append(dict(id="hub",position=(0,0),degree=len(owners),wallIds=[]))
        for name in owners:
            edges.append(dict(startNodeId="tip-"+name,endNodeId="hub",wallIds=[],openingIds=[],
                              connectionId="p1:framed-corner:1",materialWallIds=owners[:],
                              sourceIds=sorted(k["id"] for k in raw["primitives"]),
                              connectionKind="SourceBackedPartitionT" if tee else "SourceBackedLiningContact",
                              contributesWallMaterial=False))
    return page,raw


class PanelJointChecks(unittest.TestCase):
    @staticmethod
    def layout():
        # The leftmost panel carries a return five units inside its tip.
        # Four one-half-unit straight seams establish the construction gap.
        from score_placement import _unit, _scaled
        raw = dict(walls=[], placementDecisions=[], openings=[], primitives=[])
        ready, nodes, edges = [], [], []
        page = dict(wallGraph=dict(nodes=nodes, edges=edges), openings=[], barriers=[],
                    walls=[], wallSets=dict(readyWallIds=ready))

        def node(p, k):
            nodes.append(dict(id=str(len(nodes)), position=p, wallIds=[k], degree=0))
            return nodes[-1]["id"]

        def edge(i, j, owners):
            for n in (i, j):
                nodes[int(n)]["degree"] += 1
            edges.append(dict(startNodeId=i, endNodeId=j, wallIds=owners, openingIds=[],
                              contributesWallMaterial=bool(owners)))

        def panel(a, b, hub=False):
            k = f"authored-precast-panel:1:{len(ready)+1}"
            ready.append(k)
            d = _unit(a, b)
            n = (-d[1], d[0])
            ids = []
            def native(shape):
                ids.append(f"{k}:{len(ids)}")
                raw["primitives"].append(dict(id=ids[-1], shape=shape))
            for value in (f"PC-{len(ready)}", "+0,020", "1700", "kg"):
                native(dict(kind="text", value=value))
            for t in (-5, 5):
                native(dict(kind="line", start=_scaled(a, n, t), end=_scaled(b, n, t)))
            for p in (a, b):
                native(dict(kind="line", start=_scaled(p, n, -5), end=_scaled(p, n, 5)))
            span = dict(start=a, end=b)
            decision = dict(wallId=k, status="Ready", reason="source_bounded_precast_panel",
                            openingIds=[], supportSourceIds=ids)
            raw["placementDecisions"].append(decision)
            raw["walls"].append(dict(id=k, **span, thickness=10., body="ParallelFaces", sourceIds=ids))
            page["walls"].append(dict(wallId=k, centerLine=span, thickness=10., sourceIds=ids,
                                      decision=decision, openingIntervals=[]))
            page["barriers"].append(dict(wallId=k, thickness=10., thicknessKnown=True,
                                         requiresReview=False, sourceIds=ids, spans=[span]))
            ends = [node(a, k), node(b, k)]
            split = node((5., 0.), k) if hub else ends[0]
            if hub:
                edge(ends[0], split, [k])
            edge(split, ends[1], [k])
            return ends, split

        straight = [panel((100.5*i, 0.), (100.5*i+100., 0.), i == 0) for i in range(5)]
        butt, _ = panel((5., 5.5), (5., 105.5))
        sources = [dict(e, id=f"body{i}", kind="Wall") for i, e in enumerate(edges)]
        def joint(i, j):
            owners = sorted([nodes[int(n)]["wallIds"][0] for n in (i, j)])
            proof = sorted(s for w in raw["walls"] if w["id"] in owners for s in w["sourceIds"])
            key = f"p1:connection-edge:{len(sources)+1}"
            edge(i, j, [])
            sources.append(dict(edges[-1], id=key, kind="PanelJoint", sourceIds=proof,
                                evidence="source_supported_panel_seam_no_material", addsWallMaterial=False))
            sources[-1]["wallIds"] = owners
            edges[-1].update(connectionId=key, connectionKind="PanelJoint",
                             sourceIds=proof, materialWallIds=owners)
        for a, b in zip(straight, straight[1:]):
            joint(a[0][1], b[0][0])
        joint(butt[0], straight[0][1])
        page["exteriorConnections"] = dict(edges=deepcopy(sources), nodes=deepcopy(nodes))
        raw["exteriorConnections"] = deepcopy(page["exteriorConnections"])
        return page, raw

    def test_retains_terminal_beyond_corner_and_rejects_unproved_seams(self):
        page, raw = self.layout()
        result = selected_graph(page, raw=raw)
        self.assertEqual(result["errors"], [])
        self.assertEqual(result["mismatches"], {})
        self.assertEqual(result["components"], 1)
        for defect in ("cap", "level", "owner", "door", "window", "projection", "duplicate",
                       "material", "sources", "detached", "missing raw", "incidence", "boundary"):
            with self.subTest(defect=defect):
                page, raw = self.layout()
                edges = page["wallGraph"]["edges"]
                if defect == "cap":
                    raw["primitives"][-2]["shape"]["end"] = (5., 5.5)
                elif defect == "level":
                    raw["primitives"][1]["shape"]["value"] = "-0.020"
                elif defect == "owner":
                    edges[-1]["materialWallIds"] = edges[-2]["materialWallIds"]
                elif defect in ("door", "window"):
                    raw["openings"].append(dict(id="passage", kind=defect.title(),
                                                start=(5., 0.), end=(5., 5.5)))
                elif defect == "projection":
                    edges.pop()
                elif defect == "duplicate":
                    edges.append(deepcopy(edges[-1]))
                elif defect == "material":
                    edges[-1]["contributesWallMaterial"] = True
                elif defect == "sources":
                    edges[-1]["sourceIds"] = edges[-1]["sourceIds"][:-1]
                elif defect == "detached":
                    page["wallGraph"]["nodes"][2]["position"] = (5.01, 0.)
                elif defect == "missing raw":
                    raw.pop("exteriorConnections")
                elif defect == "incidence":
                    edges[0]["endNodeId"] = edges[1]["endNodeId"]
                elif defect == "boundary":
                    page["placementRoomReconstruction"] = dict(rooms=[dict(id="false-room")])
                self.assertTrue(any("panel" in s for s in selected_graph(page, raw=raw)["errors"]))

    def test_repeated_seams_cannot_be_inferred_from_one_pair_or_two_families(self):
        from score_placement import _panel_seams
        for gaps in ((.4, .5, 2.), (.4, .5, .4, .5, .4, .5)):
            sections, x = {}, 0.
            for i, g in enumerate((*gaps, 0.)):
                sections[i] = dict(start=(x, 0.), end=(x+50., 0.), thickness=10.)
                x += 50.+g
            self.assertFalse(_panel_seams(sections, dict.fromkeys(sections, 0.)))

    def test_seam_width_cannot_be_borrowed_from_another_elevation(self):
        from score_placement import _panel_seams
        walls = {i: dict(start=(x, 0.), end=(x+50., 0.), thickness=10.)
                 for i, x in enumerate((0., 50.4, 100.8, 151.2, 300., 350.4, 400.8, 451.2))}
        levels = {i: 3. if 4 <= i <= 6 else 0. for i in walls}
        self.assertEqual(set(_panel_seams(walls, levels)), {(0, 1), (1, 2), (2, 3)})
        levels[7] = 3.
        self.assertEqual(len(_panel_seams(walls, levels)), 6)


class SectionContactChecks(unittest.TestCase):
    def test_recovered_tee_retains_exact_receipt_and_opening_veto(self):
        from score_placement import _section_link
        for prefix,reason in [
                ("sparse-body", "sparse_wall_section"),
                ("overprinted-core", "overprinted_core"),
                ("verified-body", "verified_wall_section"),
                ("outlined-raster", "outlined_raster_section"),
                ("compound-body", "compound_wall_section")]:
            stem, host = prefix+":p1:1", "measured-section:p1:2"
            src = "pdf:p1:path:3:subpath:1"
            walls = {k:dict(body="FilledBody",thickness=4.,sourceIds=[src],
                           decision=dict(status="Ready", reason=r),
                           centerLine=dict(start=a,end=b))
                     for k,r,a,b in [(stem,reason,(0.,-20.),(0.,-2.)),
                                     (host,"source_bounded_wall_section",(-30.,0.),(30.,0.))]}
            if prefix in ("outlined-raster", "compound-body"):
                walls[stem]["body"] = "ParallelFaces"
            link = dict(materialWallIds=[stem,host], sourceIds=[src],connectionId="p1:section-through:1",
                        contributesWallMaterial=False,openingIds=[],wallIds=[],startNodeId="t",endNodeId="h")
            nodes = dict(t=dict(position=(0.,-2.)),h=dict(position=(0.,0.)))
            raw = dict(pageNumber=1,openings=[])
            ink = {src:{}, "second":{}}
            def check():
                return _section_link([link],nodes,walls,dict(t={stem},h={host}),dict(t=2,h=3),
                                     ink,raw,[])
            if prefix == "compound-body":
                self.assertFalse(check())
                walls[stem]["sourceIds"].append("second")
                link["sourceIds"].append("second")
            if prefix == "verified-body":
                self.assertTrue(check())
                walls[stem]["body"] = "ParallelFaces"
                self.assertFalse(check())
                walls[stem]["sourceIds"].append("second")
                link["sourceIds"].append("second")
                ink[src]["strokeWidth"] = .5
                self.assertFalse(check())
                ink["second"]["strokeWidth"] = .5
            self.assertTrue(check())
            raw["openings"].append(dict(start=(-3.,-1.),end=(3.,-1.)))
            self.assertFalse(check())
            raw["openings"].clear()
            nodes["t"]["position"] = walls[stem]["centerLine"]["end"] = (0.,-2.0000001)
            self.assertFalse(check())
            nodes["t"]["position"] = walls[stem]["centerLine"]["end"] = (0.,-2.)
            walls[stem]["decision"]["reason"] = "source_bounded_wall_section"
            self.assertFalse(check())

    def test_section_links_need_complete_support_and_clear_openings(self):
        from score_placement import _section_link, _section_masks
        for corner in (True, False):
            ids = ["measured-section:p1:1", "measured-section:p1:2"]
            nodes = {k: dict(position=p) for k,p in (("t",(0,-2)),("s",(2,0)),("h",(0,0)))}
            incidence = dict(t={ids[0]},s={ids[1]},h=set() if corner else {ids[1]})
            degree = dict(t=2,s=2,h=2 if corner else 3)
            walls = {ids[i]:dict(body="FilledBody",thickness=4.,sourceIds=["native"],
                                 decision=dict(status="Ready",reason="source_bounded_wall_section"),
                                 centerLine=dict(start=a,end=b))
                     for i,(a,b) in enumerate([((0,-30),(0,-2)),((2 if corner else -30,0),(30,0))])}
            key = "p1:section-corner:1" if corner else "p1:section-through:1"
            links = [dict(materialWallIds=ids, sourceIds=["native"],connectionId=key,
                          contributesWallMaterial=False,openingIds=[],wallIds=[],
                          startNodeId=tip,endNodeId="h") for tip in ("ts" if corner else "t")]
            poly = [(-2,-30),(2,-30),(2,-2),(30,-2),(30,2),(-2,2)]
            ink = {"native":dict(shape=dict(kind="polyline",filled=True,closed=True,points=poly))}
            raw = dict(pageNumber=1,openings=[])
            def check():
                return _section_link(links,nodes,walls,incidence,degree,ink,raw,list(_section_masks(ink)))
            self.assertTrue(check())
            raw["openings"].append(dict(start=(-3,-1),end=(3,-1)))
            self.assertFalse(check())
            raw["openings"].clear()
            nodes["h"]["position"] = (0.,.01)
            self.assertFalse(check())
            nodes["h"]["position"] = (0.,0.)
            if corner:
                poly[-1] = (-1.9,2.)
                self.assertFalse(check())
                poly[-1] = (-2.,2.)
                ink["mask"] = dict(shape=dict(kind="image",min=(-.1,-.1),max=(.1,.1)))
                self.assertFalse(check())
                del ink["mask"]
            links[0]["sourceIds"] = ["wrong"]
            self.assertFalse(check())


class GrayContactChecks(unittest.TestCase):
    def test_only_exact_reciprocal_visible_paint_splits_an_intact_host(self):
        ids = ["stem-paint","host-paint"]
        owners = ["neutral-strip:1:1","neutral-strip:1:2"]
        page = dict(wallGraph=dict(nodes=[],edges=[]), exteriorConnections=dict(nodes=[],edges=[]),
                    walls=[], barriers=[], wallSets=dict(readyWallIds=owners), openings=[])
        raw = dict(pageNumber=1,primitives=[],walls=[],placementDecisions=[],openings=[],
                   finishVisibility=dict(status="available",neutralStripIds=sorted(ids)))
        graph = page["wallGraph"]
        for i,(axis,ring) in enumerate([
            ([(0,-60),(0,-2)],[(-2,-60),(2,-60),(2,-2),(-2,-2)]),
            ([(-60,0),(0,0),(60,0)],[(-60,-2),(60,-2),(60,2),(-60,2)])]):
            owner = owners[i]
            span = dict(start=axis[0],end=axis[-1])
            data = dict(sourceIds=[ids[i]],thickness=4.,body="FilledBody")
            d = dict(wallId=owner,status="Ready",reason="source_bounded_gray_strip",supportSourceIds=[ids[1-i]])
            raw["primitives"].append(dict(id=ids[i],shape=dict(points=ring,kind="polyline",filled=True,closed=True)))
            raw["walls"].append(dict(id=owner,**span,**data))
            raw["placementDecisions"].append(d)
            page["walls"].append(dict(wallId=owner,centerLine=span,decision=d,spans=[span],openingIntervals=[],**data))
            page["barriers"].append(dict(wallId=owner,spans=[span],thicknessKnown=True,requiresReview=False,**data))
            for j,point in enumerate(axis):
                graph["nodes"].append(dict(id=str(point),degree=1 if j!=1 else len(axis),
                                           position=point,wallIds=[owner]))
                if j:
                    graph["edges"].append(dict(startNodeId=str(axis[j-1]),endNodeId=str(point),
                                               wallIds=[owner],openingIds=[],contributesWallMaterial=True))
        graph["edges"].append(dict(startNodeId="(0, -2)",endNodeId="(0, 0)",wallIds=[],openingIds=[],
                                   materialWallIds=owners[:],sourceIds=ids[:],connectionId="p1:gray-through:1",
                                   connectionKind="SourceBackedLiningContact",contributesWallMaterial=False))
        self.assertEqual(selected_graph(page,raw=raw)["errors"],[])
        for change in [
            lambda p,r:r["finishVisibility"]["neutralStripIds"].pop(),
            lambda p,r:r["placementDecisions"][0]["supportSourceIds"].clear(),
            lambda p,r:r["primitives"][1]["shape"]["points"].__setitem__(0,(-1.99,-2.)),
            lambda p,r:r["openings"].append(dict(id="cut",start=(1,-1),end=(3,-1))),
            lambda p,r:p["wallGraph"]["edges"][-1].update(connectionId="p1:lining-contact:1"),
            lambda p,r:p["wallGraph"]["edges"][-1]["sourceIds"].reverse(),
            lambda p,r:p["wallGraph"]["edges"][-1]["materialWallIds"].reverse(),
            lambda p,r:p["barriers"][0].update(spans=[dict(start=(0,-60),end=(0,-2.01))]),
            lambda p,r:p["wallGraph"]["nodes"][3].update(position=(0,.001)),
        ]:
            p,r=deepcopy((page,raw))
            change(p,r)
            self.assertTrue(selected_graph(p,raw=r)["errors"])


class FramedContactChecks(unittest.TestCase):
    def test_sliding_tracks_need_two_distinct_matching_leaves_and_both_end_caps(self):
        from score_placement import _frame_receipts
        shapes = []
        for role,w,pen in [("Wall",2.7,.6),("Stud",1.9,.15)]:
            for x in (0,36):
                shapes.append((role,pen,dict(kind="line",start=(x,-w),end=(x,w))))
        for x,y in [(0,-2),(16,0)]:
            shapes.append(("Door",.15,dict(kind="polyline",closed=True,filled=False,
                          points=[(x,y),(x+20,y),(x+20,y+2),(x,y+2)])))
        primitives = [dict(id=f"pdf:path:{i}",layer="Unit|A-"+role,strokeWidth=pen,shape=shape)
                      for i,(role,pen,shape) in enumerate(shapes)]
        door = dict(id="capped-bypass:1:1",kind="Door",operation="Sliding",start=(0,0),end=(36,0),
                    requiresReview=True,hostWallId="",hostWallIds=[],swingObservations=[],
                    evidence="CappedBypassDoor",sourceIds=[p["id"] for p in primitives])
        page = dict(wallGraph=dict(nodes=[],edges=[]),walls=[],barriers=[],
                    openings=[dict(door,placementHostWallIds=[])])
        raw = dict(pageNumber=1,primitives=primitives,walls=[],placementDecisions=[],openings=[door])
        self.assertEqual(_frame_receipts(page, raw)[2],[])
        for change in [
            lambda p,r:r["primitives"][5].update(layer="Unit|A-Furniture"),
            lambda p,r:r["primitives"][3]["shape"].update(end=(36.,.75)),
            lambda p,r:r["primitives"][5]["shape"].update(points=[(16,-2),(36,-2),(36,0),(16,0)]),
            lambda p,r:r["primitives"][4]["shape"].update(points=[(0,-2),(16,-2),(16,0),(0,0)]),
            lambda p,r:r["openings"][0]["sourceIds"].reverse(),
            lambda p,r:p["openings"][0].update(placementHostWallIds=["left","right"]),
        ]:
            p,r = deepcopy((page,raw))
            change(p,r)
            self.assertTrue(_frame_receipts(p,r)[2])

    def test_composite_swing_is_observed_only_and_keeps_both_jambs_clear(self):
        page,raw = framed_contacts()
        # A quarter-circle and its radial leaf, with three-part returns.
        # The second jamb is slightly deeper. Replacing the real corners
        # with a rotated rectangle would project into a neighboring wall.
        shape = [dict(kind="arc",center=(101,50),radius=28,startAngle=0,sweep=1.5707963267948966),
                 dict(kind="line",start=(101,50),end=(101,78))]
        for x,h in [(100,53),(130,53.002)]:
            shape.extend(dict(kind="line",start=(x,y),end=(x,z)) for y,z in ((47,49),(49,51),(51,h)))
        ink = [dict(id=f"pdf:door:{i}",layer="Unit|A-Door",strokeWidth=.2,shape=s)
               for i,s in enumerate(shape)]
        raw["primitives"].extend(ink)
        obs = dict(hinge=(101,50),closedTip=(129,50),openTip=(101,78),leafTolerance=.084,
                   openLeafSourceIds=["pdf:door:1"],arcSourceId="pdf:door:0")
        door = dict(id="swing",evidence="CompositeJambSwing",kind="Door",operation="Hinged",
                    start=(100,50),end=(130,50.001),hinge=(101,50),hostWallId="",hostWallIds=[],
                    requiresReview=True,swingObservations=[obs],sourceIds=[p["id"] for p in ink])
        raw["openings"] = [door]
        page["openings"] = [dict(deepcopy(door),placementHostWallIds=[])]
        self.assertEqual(hosted_openings(page,page,raw)["errors"],[])
        for mutate in [
            lambda p,r:r["primitives"][-8]["shape"].update(radius=27),
            lambda p,r:r["primitives"][-7]["shape"].update(start=(104,50)),
            lambda p,r:r["primitives"][-2]["shape"].update(end=(130,49.5)),
            lambda p,r:p["openings"][0].update(placementHostWallIds=["stud-return:1:1"]),
            lambda p,r:p["barriers"][0].update(junctionMaterial=[dict(outline=((105,48),(106,48),(106,49),(105,49)))]),
            lambda p,r:p["wallGraph"]["edges"][0].update(openingIds=["swing"])]:
            bad,evidence = deepcopy((page,raw))
            mutate(bad,evidence)
            self.assertTrue(hosted_openings(bad,page,evidence)["errors"])

    def test_identical_source_terminal_proof_is_required_for_every_arm(self):
        for tee in (False,True):
            page,raw = framed_contacts(tee=tee)
            result = selected_graph(page,raw=raw)
            self.assertEqual(result["errors"],[])
            self.assertEqual(result["partitionTs"], int(tee))
            self.assertEqual(result["liningContacts"], 0 if tee else 2)
            def corrupt(p,r):
                r["primitives"][2]["shape"]["end"]=(-5,3.5)
            for attack in [corrupt,
                lambda p,r:r["primitives"][1].update(layer="Cabinet|A-Stud"),
                lambda p,r:r["openings"].append(dict(id="cross",kind="Door",start=(-30,0),end=(30,0))),
                lambda p,r:r["placementDecisions"][0].update(status="Review"),
                lambda p,r:p["wallGraph"]["edges"][-1].update(sourceIds=["other"]),
                lambda p,r:p["wallGraph"]["edges"][-1].update(contributesWallMaterial=True),
                lambda p,r:p["wallGraph"]["nodes"][-1].update(position=(.001,0)),
                lambda p,r:r["primitives"].append(dict(id="mask",shape=dict(kind="image",min=(-1,-1),max=(1,1))))]:
                bad, evidence = deepcopy((page,raw))
                attack(bad,evidence)
                self.assertTrue(selected_graph(bad,raw=evidence)["errors"])
            self.assertTrue(selected_graph(page)["errors"])

    def test_full_frame_proof_allows_only_the_measured_casing_gain(self):
        page,raw = framed_contacts(window=True)
        old = deepcopy(page)
        old["openings"] = [dict(raw["openings"][0],sourceIds=raw["openings"][0]["sourceIds"][:4],
                                start=(3,0),end=(37,0),placementHostWallIds=[])]
        self.assertEqual(selected_graph(page,raw=raw)["errors"],[])
        result = hosted_openings(page,old,raw)
        self.assertEqual(result["errors"],[])
        self.assertEqual(result["gainedByKind"],{"Window":1})
        old["openings"][0]["start"] = (7,0)
        self.assertTrue(hosted_openings(page,old,raw)["errors"])
        for attack in [
            lambda p,r:r["primitives"][-1]["shape"].update(end=(31,3.5)),
            lambda p,r:r["primitives"][2]["shape"].update(start=(1,-3.5)),
            lambda p,r:r["primitives"][3].update(layer="Unit|A-Cabinet"),
            lambda p,r:r["walls"][1].update(sourceIds=["fake"]),
            lambda p,r:p["wallGraph"]["edges"][-1].update(connectionKind="DoorThreshold"),
            lambda p,r:p["openings"][0]["placementHostWallIds"].reverse(),
            lambda p,r:p["openings"][0]["placementThreshold"].update(end=(39,0)),
            lambda p,r:p["barriers"][0].update(materialLayers=[dict(outline=((10,1),(12,1),(12,3),(10,3)))]),
            lambda p,r:r["openings"].append(dict(id="cross",kind="Door",start=(5,-20),end=(5,20)))]:
            bad,evidence = deepcopy((page,raw))
            attack(bad,evidence)
            self.assertTrue(selected_graph(bad,raw=evidence)["errors"])
            self.assertTrue(hosted_openings(bad,page,evidence)["errors"])



class CompositeContactChecks(unittest.TestCase):
    def test_withheld_shell_requires_two_distinct_interior_swings(self):
        poly = [(0,0),(60,0),(60,50),(0,50)]
        shell = dict(reason="UnresolvedInteriorPartitions",polygon=poly,annotationCount=0,
                     areaDrawingUnitsSquared=3000,requiresReview=True,openingIds=["entry"],
                     wallIds=["a","b","c"],interiorOpeningIds=["d1","d2"])
        parts = {tuple(sorted((a,b))):[dict(wallIds=[key] if key else [],
                    openingIds=[] if key else ["entry"])]
                 for a,b,key in zip(poly,poly[1:]+poly[:1],["a","b","c",""])}
        openings = [dict(id="entry",kind="Door")]
        ink = {}
        for i,x in enumerate((10,30),1):
            start,end,tip = (x,10),(x,20),(x+10,10)
            arc,leaf = f"arc{i}",f"leaf{i}"
            ink[arc] = dict(shape=dict(kind="arc",center=start,radius=10))
            ink[leaf] = dict(shape=dict(kind="line",start=start,end=tip))
            obs = dict(arcSourceId=arc,openLeafSourceIds=[leaf],hinge=start,
                       openTip=tip,closedTip=end,leafTolerance=.25)
            openings.append(dict(id=f"d{i}",evidence="WallGapSwing",kind="Door",
                                 operation="Hinged",start=start,end=end,requiresReview=True,
                                 sourceIds=[arc,leaf],swingObservations=[obs],placementHostWallIds=[]))
        self.assertTrue(_unresolved_face(shell,openings,parts,ink,[]))
        for edit in [
            lambda s,o,i:s.update(interiorOpeningIds=["d1","d1"]),
            lambda s,o,i:o[-1].update(placementHostWallIds=["a"]),
            lambda s,o,i:i["leaf2"]["shape"].update(end=(32,10)),
            lambda s,o,i:o[-1].update(start=(100,10),end=(100,20))]:
            trace,rows,marks = deepcopy((shell,openings,ink))
            edit(trace,rows,marks)
            self.assertFalse(_unresolved_face(trace,rows,parts,marks,[]))

    def test_frame_pier_requires_stud_and_wall_closures_and_casing(self):
        page,raw = framed_contacts(window=True)
        old = page["walls"][0]["wallId"]
        key = "frame-pier:1:1"
        proof = ["pdf:far:stud","pdf:far:wall","pdf:path:3","pdf:path:4"]
        for i,extent in enumerate((3.5,5)):
            raw["primitives"].append(dict(id=proof[i],layer="Unit|A-"+("Stud","Wall")[i],
                shape=dict(kind="line",start=(-60,-extent),end=(-60,extent)),strokeWidth=.25))
        for w in (page["walls"][0],page["barriers"][0]):
            w.update(wallId=key)
        raw["walls"][1].update(id=key)
        for d in (page["walls"][0]["decision"],raw["placementDecisions"][0]):
            d.update(wallId=key,reason="source_bounded_framed_stock",supportSourceIds=proof)
        page["wallSets"]["readyWallIds"][0]=key
        page["wallGraph"]["edges"][0]["wallIds"]=[key]
        page["wallGraph"]["edges"][-1]["materialWallIds"][0]=key
        page["openings"][0]["placementHostWallIds"][0]=key
        for node in page["wallGraph"]["nodes"]:
            if node["wallIds"]==[old]:
                node["wallIds"]=[key]
        self.assertEqual(selected_graph(page,raw=raw)["errors"],[])
        for corrupt in [
            lambda p,r:r["primitives"][-1]["shape"].update(end=(-60,4)),
            lambda p,r:r["primitives"][-2].update(layer="Unit|A-Fixture"),
            lambda p,r:r["primitives"][3]["shape"].update(filled=True),
            lambda p,r:r["primitives"][4]["shape"].update(start=(-58,-3.5))]:
            bad,scan = deepcopy((page,raw))
            corrupt(bad,scan)
            self.assertTrue(selected_graph(bad,raw=scan)["errors"])

    def test_shared_floor_needs_disjoint_full_width_contours_and_clear_seam(self):
        face = [(.1,.1),(20.9,.1),(20.9,10.9),(.1,10.9)]
        anchors,ink = [],[]
        room = dict(roomBasis="SharedOpenFloor",areaSourceIds=["a1","a2"],floorZones=[])
        for i,x in enumerate((.5,10.5),1):
            floor,tag = f"f{i}",f"a{i}"
            pts = [(x,.5),(x+10,.5),(x+10,10.5),(x,10.5)]
            ink.extend([dict(id=floor,shape=dict(kind="polyline",filled=True,closed=True,points=pts)),
                        dict(id=tag,shape=dict(kind="text",value="10"))])
            anchors.append(dict(areaSourceIds=[tag],areaSquareMeters=10,anchor=(x+2,3),
                                floorFootprint=dict(sourceId=floor,polygon=pts)))
            room["floorZones"].append(dict(floorSourceId=floor,polygon=pts,areaSourceIds=[tag],
                                           printedAreaSquareMeters=10))
        check = lambda axes: _shared_floor(room,face,anchors,ink,1,axes)
        self.assertTrue(check([]))
        self.assertFalse(check([dict(start=(10.5,4),end=(10.5,6))]))
        self.assertFalse(check([dict(start=(9,5),end=(12,5))]))
        room["floorZones"][1]["polygon"][0]=(10.6,.5)
        self.assertFalse(check([]))

    def test_pair_of_visible_plies_requires_one_common_diagonal(self):
        page,raw = framed_contacts()
        ids = ["pdf:core:a","pdf:core:b"]
        owners = [f"composite-stock:1:{i}" for i in (1,2)]
        raw["finishVisibility"] = dict(compositePaintIds=ids)
        page["wallSets"]["readyWallIds"] = owners
        for i,(sid,owner,poly) in enumerate(zip(ids,owners,[
                [(-60,-3.5),(3.5,-3.5),(-3.5,3.5),(-60,3.5)],
                [(3.5,-3.5),(3.5,60),(-3.5,60),(-3.5,3.5)]])):
            raw["primitives"].append(dict(id=sid,layer="Partition",
                                         shape=dict(kind="polyline",points=poly,filled=True)))
            raw["walls"][i].update(id=owner,sourceIds=[sid])
            for d in [raw["placementDecisions"][i],page["walls"][i]["decision"]]:
                d.update(wallId=owner,reason="source_bounded_composite_stock",supportSourceIds=[])
            for w in [page["walls"][i],page["barriers"][i]]:
                w.update(wallId=owner,sourceIds=[sid])
            for n in page["wallGraph"]["nodes"][i*2:i*2+2]:
                n["wallIds"]=[owner]
            page["wallGraph"]["edges"][i]["wallIds"]=[owner]
            page["wallGraph"]["edges"][i+2].update(connectionId="p1:composite-joint:1",
                                                   sourceIds=ids,materialWallIds=owners)
        self.assertEqual(selected_graph(page,raw=raw)["errors"],[])
        for corrupt in [
            lambda p,r:r["primitives"][-1]["shape"]["points"].__setitem__(0,(3.5,-2.5)),
            lambda p,r:r["finishVisibility"].update(compositePaintIds=ids[:1]),
            lambda p,r:p["wallGraph"]["nodes"][-1].update(position=(.2,0)),
            lambda p,r:p["wallGraph"]["edges"][-1].update(sourceIds=ids[::-1]),
            lambda p,r:p["wallGraph"]["edges"][-1].update(contributesWallMaterial=True)]:
            bad,scan = deepcopy((page,raw))
            corrupt(bad,scan)
            self.assertTrue(selected_graph(bad,raw=scan)["errors"])

    def test_composite_door_pair_requires_both_measured_caps(self):
        page,raw = framed_contacts(window=True)
        shape = [dict(kind="arc",center=(1,0),radius=38,startAngle=0,sweep=1.5707963267948966),
                 dict(kind="line",start=(1,0),end=(1,38))]
        owners = ["composite-stock:1:1","composite-stock:1:2"]
        page["wallSets"]["readyWallIds"] = owners
        for i,(x,owner) in enumerate(zip((0,40),owners)):
            src = [f"pdf:door:{j}" for j in range(len(shape),len(shape)+3)]
            shape.extend(dict(kind="line",start=(x,y),end=(x,z)) for y,z in ((-5,-2),(-2,2),(2,5)))
            raw["walls"][i+1].update(id=owner)
            for d in [raw["placementDecisions"][i],page["walls"][i]["decision"]]:
                d.update(wallId=owner,reason="source_bounded_composite_stock",supportSourceIds=src)
            for w in [page["walls"][i],page["barriers"][i]]:
                w.update(wallId=owner)
            for n in page["wallGraph"]["nodes"][i*2:i*2+2]:
                n["wallIds"]=[owner]
            page["wallGraph"]["edges"][i]["wallIds"]=[owner]
        ink = [dict(id=f"pdf:door:{i}",layer="Unit|A-Door",strokeWidth=.2 if i<2 else .4,shape=s)
               for i,s in enumerate(shape)]
        raw["primitives"].extend(ink)
        obs = dict(hinge=(1,0),closedTip=(39,0),openTip=(1,38),leafTolerance=.1,
                   openLeafSourceIds=["pdf:door:1"],arcSourceId="pdf:door:0")
        door = dict(id="unit",evidence="CompositeJambSwing",kind="Door",operation="Hinged",
                    start=(0,0),end=(40,0),hinge=(1,0),hostWallId="",hostWallIds=[],
                    requiresReview=True,swingObservations=[obs],sourceIds=[p["id"] for p in ink])
        raw["openings"]=[door]
        row=page["openings"][0]
        row.update(door,placementHostWallIds=owners)
        page["wallGraph"]["edges"][-1].update(connectionKind="DoorThreshold",
                         connectionId="composite-portal:unit",materialWallIds=owners)
        self.assertEqual(hosted_openings(page,page,raw)["errors"],[])
        self.assertEqual(selected_graph(page,raw=raw)["errors"],[])
        for corrupt in [
            lambda p,r:r["primitives"][-1].update(strokeWidth=.15),
            lambda p,r:r["primitives"][-1]["shape"].update(start=(40,2.08)),
            lambda p,r:p["openings"][0].update(placementThreshold=dict(start=(0,0),end=(39,0))),
            lambda p,r:p["wallGraph"]["edges"][-1].update(connectionKind="WindowThreshold")]:
            bad,scan=deepcopy((page,raw))
            corrupt(bad,scan)
            self.assertTrue(selected_graph(bad,raw=scan)["errors"])


class RasterSymbolChecks(unittest.TestCase):
    @staticmethod
    def survey(door):
        width,height = 360,280
        image,face = "image","raster:face:1"
        src = dict(kind="line",start=(20,50),end=(100,50))
        info = dict(renderWidth=width,renderHeight=height,analysisRevision=1,
                    route="raster",threshold=174,sourceImageIds=[image],rasterSourceIds=[face])
        inks = {image:dict(shape=dict(kind="image",min=(0,0),max=(width,height))),face:dict(shape=src)}
        op = dict(page=1,requiresReview=True,hostWallId="",hostWallIds=[])
        if door:
            seed = dict(vertical=False,cross=[50,70],cuts=[[100,180],[100,180]],
                        reversed=False,positive=True,quarter=True)
            x,y,u,v = 77,49,203,161
            field = "pixelSwings"
            receipt = dict(seed=seed)
            obs = dict(arcSourceId=image,openLeafSourceIds=[image],hinge=(100,66),
                       closedTip=(178,66),openTip=(100,144),leafTolerance=3.)
            op.update(id="pixel-swing:1:1",kind="Door",evidence="RasterPixelSwing",
                      operation="Hinged",start=(100,60),end=(180,60),
                      sourceIds=[image,face],hinge=obs["hinge"],swingObservations=[obs])
            def dark(i,j):
                return ((50<=j<=70 and (i<100 or i>=180)) or
                        (i==100 and 71<=j<=144) or
                        (i>=100 and j>=66 and abs(((i-100)**2+(j-66)**2)**.5-78)<.8))
        else:
            src.update(start=(140,50),end=(220,50))
            x,y,u,v = 38,40,323,88
            field = "rasterCasedWindows"
            receipt = dict(vertical=False,faceId=face,casing=50,center=180,depth=20,
                           inward=1,jambs=[140,220])
            op.update(id="pixel-cased-window:1:1",kind="Window",operation="Unknown",
                      evidence="RasterCasedWindow",sourceIds=[image],start=(140.5,60.5),end=(220.5,60.5))
            def dark(i,j):
                return ((i==180 and 40<=j<=50) or (140<=i<=220 and j in (50,60,70)) or
                        (i in (140,220) and 50<=j<=70) or ((i<140 or i>220) and 53<=j<=69))
        mask = [bool(dark(i,j)) for j in range(y,v) for i in range(x,u)]
        receipt["patch"] = dict(bounds=[x,y,u,v],neutralInk=mask,luma=[0 if k else 255 for k in mask])
        info[field] = [receipt]
        raw = dict(pdfInput=info,width=width,height=height,pageNumber=1,openings=[deepcopy(op)])
        page = dict(openings=[dict(op,placementHostWallIds=[])],wallGraph=dict(edges=[]))
        return page,raw,inks,field

    def test_mask_shape_image_and_face_required_and_unhosted(self):
        for door in (False,True):
            page,raw,ink,field = self.survey(door)
            self.assertEqual(raster_symbols(page,raw,ink,[],{}),[])
            self.assertTrue(raster_symbols(page,raw,ink,[("wall",[(150,55),(160,55),(160,65),(150,65)])],{}))
            for corrupt in [
                lambda p,r,k:k["image"]["shape"].update(max=(120,280)),
                lambda p,r,k:k["raster:face:1"]["shape"].update(end=(60,65)),
                lambda p,r,k:r["pdfInput"][field].append(r["pdfInput"][field][0]),
                lambda p,r,k:p["openings"][0].update(placementHostWallIds=["other"]),
                lambda p,r,k:p["wallGraph"]["edges"].append(dict(openingIds=[p["openings"][0]["id"]])),
                lambda p,r,k:p["openings"][0].update(end=(201,60))]:
                b,s,i = deepcopy((page,raw,ink))
                corrupt(b,s,i)
                self.assertTrue(raster_symbols(b,s,i,[],{}))
            patch = raw["pdfInput"][field][0]["patch"]
            x,y,u,v = patch["bounds"]
            for j in range(y,v):
                for i in range(x,u):
                    if (door and j>85 and i>=125) or (not door and i==140):
                        patch["neutralInk"][(j-y)*(u-x)+i-x] = False
            self.assertTrue(raster_symbols(page,raw,ink,[],{}))


class PairedNetworkChecks(unittest.TestCase):
    """Simple synthetic native, source-connection and placement records with independent IDs."""

    @staticmethod
    def sample(corner=False):
        top = (24, 0)
        runs = [("a",(0,0),(6,0)), ("b",(12,0), (19,0) if corner else top),
                ("c",(24,5) if corner else top,(24,16)), ("d",(24,16),(0,16)),
                ("e",(0,16),(0,0))]
        if not corner:
            runs.append(("stem",(9,0),(9,16)))
        openings = [("passage","Door","Shutter",(6,0),(12,0),["a","b"],["leaf"])]
        symbols = {"leaf":[(6+i*.5,(-1)**i*.15) for i in range(13)]}
        if corner:
            symbols.update(left=[(19,-.5),(24.5,-.5),(24.5,5)],
                           right=[(19,.5),(23.5,.5),(23.5,5)])
            for key,host,tip in [("x","b",(19,0)),("y","c",(24,5))]:
                openings.append((key,"Window","Corner",tip,top,[host],["left","right"]))
        else:
            symbols["bay"]=[(6,16),(7,18),(11,18),(12,16)]
            # Replace the through run by two solids around the projecting bay.
            runs[3:4]=[("d",(24,16),(12,16)),("f",(6,16),(0,16))]
            openings.append(("sill","Window","Bay",(6,16),(12,16),["f","d"],["bay"]))
            # The upper threshold is a door. Its stem stops at a separate through run.
            runs[-1]=("stem",(9,8),(9,16))
            runs.append(("through",(0,8),(24,8)))
        ink = [dict(id=k,strokeWidth=.07,shape=dict(kind="polyline",points=v,closed=False,filled=False))
               for k,v in symbols.items()]
        walls,barriers,rows,decisions = {},[],[],[]
        graph = dict(nodes=[],edges=[])
        connection = dict(nodes=[],edges=[],boundaryCandidates=[])
        raw = dict(pageNumber=1,pdfInput=dict(route="vector",bands=[],rasterSourceIds=[]),
                   walls=[],openings=[],placementDecisions=decisions,primitives=ink,nodes=[],edges=[])
        loc = {}

        def segment(a,b,key,ids,hosts,kind):
            owner = kind=="Wall"
            ws,ops = ([key],[]) if owner else ([],[key])
            idx = []
            for pt in (a,b):
                i = loc.setdefault(pt,len(loc))
                idx.append(i)
                if i == len(graph["nodes"]):
                    for g in (graph,connection):
                        g["nodes"].append(dict(id=str(i),position=pt,degree=0,wallIds=[],openingIds=[]))
                for g,owners in [(connection,hosts),(graph,ws)]:
                    n = g["nodes"][i]
                    n["degree"]+=1
                    n["wallIds"]=sorted(set(n["wallIds"]+owners))
                    n["openingIds"]=sorted(set(n["openingIds"]+ops))
            name="link"+str(len(graph["edges"]))
            e=dict(startNodeId=str(idx[0]),endNodeId=str(idx[1]),wallIds=ws,openingIds=ops,
                   contributesWallMaterial=owner)
            connection["edges"].append(dict(e,id=name,kind=kind,requiresReview=True,addsWallMaterial=False,
                wallIds=sorted(hosts),sourceIds=ids,evidence="paired_wall_visible_faces" if owner else
                "paired_wall_jamb_threshold_no_material"))
            if not owner:
                e.update(connectionId=name,connectionKind=kind,materialWallIds=sorted(hosts),sourceIds=ids)
            graph["edges"].append(e)
            raw["edges"].append(dict(startNode=idx[0],endNode=idx[1],wallIds=ws,openingIds=ops))

        for key,a,b in runs:
            ids=[]
            for sign in (-.5,.5):
                i="pdf:"+str(len(ink))
                ids.append(i)
                dx,dy=(sign,0) if a[0]==b[0] else (0,sign)
                ink.append(dict(id=i,strokeWidth=.1,shape=dict(kind="line",start=(a[0]+dx,a[1]+dy),
                                                               end=(b[0]+dx,b[1]+dy))))
            for _,_,op,p,q,hosts,_ in openings:
                if op=="Corner" or key not in hosts:
                    continue
                x,y = (p,q)[hosts.index(key)]
                i = "pdf:"+str(len(ink))
                ids.append(i)
                ink.append(dict(id=i,strokeWidth=.1,shape=dict(kind="line",start=(x,y-.5),end=(x,y+.5))))
            line=dict(start=a,end=b)
            walls[key]=dict(line,id=key,page=1,sourceIds=ids,body="ParallelFaces",curve=None,
                            thickness=1.,requiresReview=True)
            body=dict(wallId=key,sourceIds=ids,thicknessKnown=True,thickness=1.,spans=[line],requiresReview=False)
            barriers.append(body)
            d=dict(wallId=key,reason="paired_wall_network",status="Ready",componentWallCount=len(runs),
                   supportSourceIds=ids,openingIds=[o[0] for o in openings if key in o[5]])
            decisions.append(d)
            rows.append(dict(body,centerLine=line,openingIntervals=[],decision=d,body="ParallelFaces"))
            extra = {} if corner else {"e":(0,8),"through":(9,8),"c":(24,8)}
            points=[a]+([extra[key]] if key in extra else [])+[b]
            for x,y in zip(points,points[1:]):
                segment(x,y,key,ids,[key],"Wall")
        raw["walls"]=list(walls.values())
        for key,kind,op,a,b,hosts,symbol in openings:
            ids=symbol+[i for h in hosts for i in walls[h]["sourceIds"]]
            raw["openings"].append(dict(id=key,page=1,evidence="PairedWallGap",sourceIds=ids,
                kind=kind,operation=op,hostWallIds=hosts,hostWallId=hosts[0],start=a,end=b,
                requiresReview=True,hinge=None))
            points=[a]+([(9,16)] if op=="Bay" else [])+[b]
            for x,y in zip(points,points[1:]):
                segment(x,y,key,ids,hosts,kind+"Threshold")
        raw["nodes"]=deepcopy(graph["nodes"])
        for d in decisions:
            key=d["wallId"]
            d["supportWallIds"]=sorted(({w for n in raw["nodes"] if key in n["wallIds"] for w in n["wallIds"]} |
                                       {w for o in raw["openings"] if key in o["hostWallIds"] for w in o["hostWallIds"]}) - {key})
            d["junctionNodeIds"]=[n["id"] for n in raw["nodes"]
                                  if d["wallId"] in n["wallIds"] and len(n["wallIds"])>1]
        raw["exteriorConnections"]=deepcopy(connection)
        page=dict(walls=rows,barriers=barriers,wallGraph=graph,exteriorConnections=connection,
                  wallSets=dict(readyWallIds=list(walls)),
                  openings=[dict(o,placementHostWallIds=o["hostWallIds"]) for o in raw["openings"]])
        return deepcopy(page),raw

    def test_direct_gaps_and_split_bay_use_native_coordinates(self):
        page,raw=self.sample()
        score=hosted_openings(page,dict(openings=[]),raw)
        self.assertEqual(score["errors"],[])
        self.assertEqual(score["bothEndsOnWalls"],2)
        self.assertEqual(score["checkedPortalSegments"],3)
        self.assertTrue(hosted_openings(page,page)["errors"])
        for mutate in (
            lambda p,r:p["openings"][0].update(placementThreshold=dict(start=(6,0),end=(12,0))),
            lambda p,r:r["openings"][1].update(operation="Glazed"),
            lambda p,r:r["primitives"][1]["shape"]["points"].__setitem__(2,(11,16)),
            lambda p,r:p["barriers"][0].update(thickness=2.),
            lambda p,r:r["primitives"][-1]["shape"].update(end=(24,7.8)),
            lambda p,r:r["placementDecisions"][0].update(junctionNodeIds=[]),
            lambda p,r:r["placementDecisions"][0].update(supportWallIds=[]),
            lambda p,r:r["primitives"][4]["shape"].update(end=(6,.3)),
            lambda p,r:r["edges"].pop(),
            lambda p,r:p["wallGraph"]["edges"].pop(),
            lambda p,r:p["wallGraph"]["edges"][-1].update(sourceIds=["bay"]),
            lambda p,r:p["wallGraph"]["edges"][-1].update(materialWallIds=["d"]),
            lambda p,r:p["exteriorConnections"]["edges"][-2].update(addsWallMaterial=True),
            lambda p,r:p["barriers"][0].update(junctionMaterial=[dict(outline=[
                (7,.2),(8,.2),(8,.4),(7,.4)])]),
        ):
            p,r=deepcopy((page,raw))
            mutate(p,r)
            self.assertTrue(hosted_openings(p,page,r)["errors"])

    def test_both_corner_arms_need_common_rail_evidence(self):
        page,raw=self.sample(True)
        result=hosted_openings(page,dict(openings=[]),raw)
        self.assertEqual(result["errors"],[])
        self.assertEqual(result["supportCounts"],{"direct/direct":1,"corner/direct":2})
        for mutate in (
            lambda p,r:r["primitives"][1]["shape"]["points"].__setitem__(1,(25,-1)),
            lambda p,r:p["openings"][-1].update(placementHostWallIds=["b"]),
            lambda p,r:p["openings"].pop(),
            lambda p,r:p["wallGraph"]["nodes"][-1].update(position=(24,.001)),
        ):
            p,r=deepcopy((page,raw))
            mutate(p,r)
            self.assertTrue(hosted_openings(p,page,r)["errors"])


class PlacementChecks(unittest.TestCase):
    def test_visible_pane_is_contiguous_and_capped_in_both_render_styles(self):
        solid = [[255]*61 for _ in range(100)]
        for i,line in enumerate(solid):
            end=min(i,99-i)
            width=40 if end<10 else 20 if end<16 else 6
            line[30-width//2:30+width//2]=[30]*width
        self.assertEqual(_glazing_pane(solid,True,80,40),[6,6])
        solid[42]=[30]*61
        self.assertIsNone(_glazing_pane(solid,True,80,40))
        panel=[[160]*37 for _ in range(100)]
        for i,line in enumerate(panel):
            for j in [10,18,26]:
                line[j]=70
            if i in (12,87):
                line[10:27]=[60]*17
        self.assertEqual(_glazing_pane(panel,False,80,16),[2,3])
        panel[87]=panel[86][:]
        self.assertIsNone(_glazing_pane(panel,False,80,16))

    def test_pixel_window_requires_both_shoulders_and_recomputed_pane_insets(self):
        # Faded, non-white paper and a narrow vertical window. The two wall
        # samples cover only the first and last ten scan lines of the receipt.
        rows=[[160]*37 for _ in range(100)]
        for i,line in enumerate(rows):
            for j in [10,18,26]:
                line[j]=70
            if i in (12,87):
                line[10:27]=[60]*17
        def patch(a,b):
            return dict(bounds=[10,90+a,47,90+b],luma=sum(rows[a:b],[]),neutralInk=[False]*(37*(b-a)))
        l=dict(vertical=True,along=[20,100],cross=[20,36],patch=patch(0,10))
        r=dict(vertical=True,along=[180,250],cross=[20,36],patch=patch(90,100))
        receipt=dict(before=0,after=1,solid=False,paneInset=[2,3],patch=patch(0,100))
        info=dict(renderWidth=300,renderHeight=300,sourceImageIds=["img"],rasterFaintStrips=[l,r])
        ink={"img":dict(shape=dict(kind="image",min=(0,0),max=(300,300)))}
        check=lambda:_glazing_receipt(receipt,info,ink,(1.,1.))
        self.assertEqual(check(),(((28.5,100.),(28.5,180.)),16.,["img"]))
        receipt["paneInset"]=[3,2]
        self.assertIsNone(check())
        receipt["paneInset"]=[2,3]
        l["patch"]["luma"][12]+=1
        self.assertIsNone(check())

    def test_splayed_contact_requires_the_recorded_corner_and_outer_face_pair(self):
        source=list("abcd")
        def arm(start,end):
            return dict(startNodeId=start,endNodeId=end,materialWallIds=["x","y"],sourceIds=source)
        def body(a,b,ids):
            return dict(centerLine=dict(start=a,end=b),thickness=10.,body="ParallelFaces",
                        sourceIds=ids,decision=dict(supportSourceIds=list(source)))
        start=(3.6,4.8)
        end=(-4.,3.)
        walls={"x":body(start,(9.6,12.8),source[:2]),"y":body(end,(-12.,9.),source[2:])}
        nodes={k:dict(position=p)for k,p in zip("abc",[start,(0.,0.),end])}
        arms=[arm("a","b"),arm("b","c")]
        check=lambda:_splayed_return(arms,nodes,walls,dict(a=["x"],b=[],c=["y"]),dict(a=2,b=2,c=2))
        self.assertTrue(check())
        nodes["b"]["position"]=(0.,.01)
        self.assertFalse(check())
        nodes["b"]["position"]=(0.,0.)
        walls["y"]["decision"]["supportSourceIds"].pop()
        self.assertFalse(check())

    def test_exterior_requires_the_signed_union_of_two_rooms_and_exact_thresholds(self):
        poly=[(0,0),(2,0),(4,0),(6,0),(9,0),(10,0),(12,0),(12,10),(9,10),(6,10),(4,10),(2,10),(0,10)]
        n=len(poly)
        nodes={i:dict(position=p)for i,p in enumerate(poly)}
        solids,openings,edges=[],[],[]
        for i,a in enumerate(poly):
            b=poly[(i+1)%n]
            edge=dict(startNodeId=i,endNodeId=(i+1)%n,wallIds=[],openingIds=[],contributesWallMaterial=False)
            if i in (1,4,10):
                key=str(i)
                kind="Door" if i==4 else "Window"
                neighbors=[str(i-1),str(i+1)]
                edge.update(connectionKind=kind+"Threshold",openingIds=[key],materialWallIds=neighbors)
                openings.append(dict(id=key,kind=kind,placementHostWallIds=neighbors,sourceIds=["ink"],
                                     placementThreshold=dict(start=a,end=b)))
            else:
                edge.update(contributesWallMaterial=True,wallIds=[str(i)])
                solids.append(dict(wallId=str(i),thickness=1.))
            edges.append(edge)
        ring=dict(nodeIds=list(range(n)),edgeIndices=list(range(n)),areaDrawingUnitsSquared=120,
                  polygon=poly,closed=True,requiresReview=True,wallIds=[b["wallId"]for b in solids],
                  openingIds=[o["id"]for o in openings],exteriorStatus="source_supported_final_wall_axis_cycle")
        page=dict(openings=openings,barriers=solids,wallGraph=dict(edges=edges),
                  placementRoomReconstruction=dict(uncertainBoundaries=[]),exteriorConnections=dict(boundaryCandidates=[]),
                  placementExteriorReconstruction=dict(boundaryCandidates=[ring],requiresReview=True,
                                                       basis="FinalWallGraphRoomUnion"))
        rooms={"A":poly[:4]+poly[9:],"B":poly[3:10]}
        self.assertEqual(_final_exterior(page,rooms,nodes),{"4":("B",1)})
        # Split the closing corner across the start of the directed walk.
        candidate,points,areas = deepcopy((page,nodes,rooms))
        trace = candidate["placementExteriorReconstruction"]["boundaryCandidates"][0]
        points[n] = dict(position=(0,.5))
        points[n+1] = dict(position=(.5,0))
        for edge in candidate["wallGraph"]["edges"]:
            if edge["startNodeId"]==0:
                edge["startNodeId"]=n+1
            if edge["endNodeId"]==0:
                edge["endNodeId"]=n
        for sid,wall_id,span in [("north","0",((.5,0),(2,0))),("west",str(n-1),((0,10),(0,.5)))]:
            stock = next(w for w in candidate["barriers"] if w["wallId"]==wall_id)
            stock.update(sourceIds=[sid],spans=[dict(start=span[0],end=span[1])])
        for tip in (n,n+1):
            candidate["wallGraph"]["edges"].append(dict(startNodeId=tip,endNodeId=0,wallIds=[],openingIds=[],
                materialWallIds=["0",str(n-1)],sourceIds=["north","west"],connectionId="p1:composite-joint:1",
                connectionKind="SourceBackedLiningContact",contributesWallMaterial=False))
        trace["nodeIds"] = [0,n+1]+list(range(1,n))+[n]
        trace["edgeIndices"] = [n+1]+list(range(n))+[n]
        trace["polygon"] = [points[i]["position"] for i in trace["nodeIds"]]
        areas["A"] = [(0,0),(.5,0)]+areas["A"][1:]+[(0,.5)]
        self.assertEqual(_final_exterior(candidate,areas,points),{"4":("B",1)})
        candidate["wallGraph"]["edges"][-1].update(sourceIds=["north","other"])
        self.assertIsNone(_final_exterior(candidate,areas,points))
        ring["edgeIndices"][0]=1
        self.assertIsNone(_final_exterior(page,rooms,nodes))
        ring["edgeIndices"][0]=0
        openings[1]["placementThreshold"]["end"]=(10,10)
        self.assertIsNone(_final_exterior(page,rooms,nodes))

    def test_frame_axis_rejects_wrong_swing_host_and_material(self):
        from math import pi
        p,before,raw = short_swing()
        row = p["openings"][0]
        hinge = (3.2,-.4)
        old = dict(arcSourceId="arc",hinge=hinge,openTip=(6.8,-.4),closedTip=(3.2,-4.),
                   openLeafSourceIds=[],closedLeafSourceIds=["leaf"])
        raw["primitives"][0]["shape"]=dict(kind="arc",center=hinge,radius=3.6,startAngle=0.,sweep=-pi/2)
        raw["primitives"].append(dict(id="leaf",shape=dict(kind="line",start=hinge,end=old["closedTip"])))
        raw["openings"][0].update(swingObservations=[old],hinge=hinge,start=hinge,end=old["closedTip"],
                                  sourceIds=["arc","leaf"],evidence="FiniteJambSwing")
        raw["openings"][0].pop("placementHostWallIds")
        corrected = dict(old,openTip=old["closedTip"],closedTip=old["openTip"],
                         openLeafSourceIds=["leaf"],closedLeafSourceIds=[])
        reference = dict(raw["openings"][0],evidence="WallGapSwing",swingObservations=[corrected],
                         start=(3.,0.),end=(7.,0.),requiresReview=True,
                         sourceIds=["arc","leaf","left","right","w0","w2"])
        raw["frameAxis"]=[dict(opening=reference,depth=.8,originalOpeningIds=["door"])]
        row.update(reference,frameAxisSourceOpeningIds=["door"])
        p["wallGraph"]["edges"][1]["connectionId"]="frame-axis:door"
        links,errors=frame_axis_links(p,raw)
        self.assertEqual(errors,[])
        self.assertIn("door",links)
        for change in ("arc","host","material","id","moved","linked"):
            page,scan=deepcopy((p,raw))
            if change=="arc":
                scan["primitives"][0]["shape"]["radius"]+=.005
            elif change=="host":
                page["openings"][0]["placementHostWallIds"].reverse()
            elif change=="material":
                page["wallGraph"]["edges"][1]["contributesWallMaterial"]=True
            elif change=="id":
                page["openings"][0]["frameAxisSourceOpeningIds"]=["fake"]
            elif change=="moved":
                page["openings"][0]["placementThreshold"]["start"]=(3.01,0.)
            else:
                page["wallGraph"]["edges"].append(deepcopy(p["wallGraph"]["edges"][1]))
            self.assertTrue(frame_axis_links(page,scan)[1],change)

    def test_common_frame_must_keep_a_complete_perimeter_and_mullion(self):
        p=packet()
        p["barriers"]=[]
        p["wallGraph"]["edges"]=[]
        pane = dict(kind="Window",evidence="FiniteWindowAssembly",hostWallIds=["stock"])
        raw=dict(openings=[dict(pane,id="lhs",start=(1.,0.),end=(4.5,0.),sourceIds=["a"]),
                           dict(pane,id="rhs",start=(5.5,0.),end=(9.,0.),sourceIds=["b"])])
        def line(id,a,b):
            return dict(id=id,shape=dict(kind="line",start=a,end=b))
        raw["primitives"]=[line("a",(1.,0.),(4.5,0.)),line("b",(5.5,0.),(9.,0.)),
                           line("left",(0.,-1.),(0.,1.)),line("right",(10.,-1.),(10.,1.)),
                           line("top",(0.,-1.),(10.,-1.)),line("bottom",(0.,1.),(10.,1.)),
                           line("middle",(4.5,.5),(5.5,.5))]
        frame=dict(id="lhs",kind="Window",start=(0.,0.),end=(10.,0.),evidence="CompositeWindowFrame",
                   sourceIds=[r["id"] for r in raw["primitives"]],requiresReview=True)
        raw["frameAxis"]=[dict(opening=frame,depth=2.,originalOpeningIds=["lhs","rhs"])]
        p["openings"]=[dict(frame,placementHostWallIds=[],frameAxisSourceOpeningIds=["lhs","rhs"])]
        self.assertEqual(frame_axis_links(p,raw)[1],[])
        prior=deepcopy(p["openings"][0])
        self.assertEqual(frame_axis_links(p,raw,{"lhs":prior})[1],[])
        prior["frameAxisSourceOpeningIds"].reverse()
        self.assertTrue(frame_axis_links(p,raw,{"lhs":prior})[1])
        for i in range(2,len(raw["primitives"])):
            scan=deepcopy(raw)
            scan["primitives"][i]["shape"]["end"]=(0.,0.)
            self.assertTrue(frame_axis_links(p,scan)[1],i)
        self.assertTrue(frame_axis_links(p,raw,{"lhs":dict(placementHostWallIds=["prior"])})[1])

    def test_recessed_frame_does_not_snap_to_missing_faces_or_another_layer(self):
        row=dict(start=(0.,0.),end=(10.,0.),placementHostWallIds=["left","right"],
                 placementThreshold=dict(start=(0.,.1),end=(10.,.1)),sourceIds=["A","B"])
        walls,barriers,ink={},{},{}
        def stroke(name,a,b):
            ink[name]=dict(layer="wall",shape=dict(kind="line",start=a,end=b))
        for key,cap,x,u in [("left","A",0.,-20.),("right","B",10.,20.)]:
            walls[key]=dict(body="ParallelFaces",sourceIds=[cap+"l",cap+"r"])
            barriers[key]=dict(thickness=1.)
            stroke(cap,(x,-.4),(x,.6))
            stroke(cap+"l",(x,-.4),(u,-.4))
            stroke(cap+"r",(x,.6),(u,.6))
        check=lambda:_recessed_terminals(row,2.,walls,barriers,ink)
        self.assertTrue(check())
        ink["Bl"]["layer"]="other"
        self.assertFalse(check())
        ink["Bl"]["layer"]="wall"
        ink["A"]["shape"]["end"]=(0.,.59)
        self.assertFalse(check())
    def test_two_axis_dimensions_require_real_witnesses_and_distinct_lengths(self):
        ids, ink = [], {}
        scale = 25.4*50/72
        for i, length in enumerate([2400, 3600, 4800, 1900, 2600, 5100]):
            def xy(x, y):
                return (y, -x) if i >= 3 else (x,y)
            def stroke(a, b):
                return dict(kind="line", start=xy(*a), end=xy(*b))
            def marks(x):
                return [stroke((x,-3),(x,8)),stroke((x-2,2),(x+2,-2))]
            width = length/scale
            label = dict(kind="text", at=xy(width/2-12,-2), height=10, value=f"{length:,}".replace(",", " "))
            shapes = [label, stroke((0,0),(width,0)), *marks(0), *marks(width)]
            for shape in shapes:
                key = str(len(ids))
                ids.append(key)
                ink[key] = dict(id=key, layer="Dimensions", strokeWidth=.1, shape=shape)
        record = dict(scaleDimensionCount=6, scaleSourceIds=ids)
        self.assertAlmostEqual(dimension_scale(record, ink),scale)
        for key, patch in [("0", dict(value="2.4")), ("6", dict(value="4 000")), ("2", dict(start=(0,0))),
                           ("3",dict(start=(-1,2))), ("19", dict(end=(5,-110)))]:
            altered = deepcopy(ink)
            altered[key]["shape"].update(patch)
            self.assertIsNone(dimension_scale(record, altered))
        self.assertIsNone(dimension_scale(dict(record,scaleSourceIds=ids[:30]+ids[:6]),ink))
        ink["3"]["layer"] = "Furniture"
        self.assertIsNone(dimension_scale(record,ink))

    def test_net_measurement_rechecks_area_scale_ring_and_annotation(self):
        data, annotations, primitives = [], [], [dict(id="ratio", shape=dict(kind="text",value="1:50"))]
        scale = 25.4*50/72
        for n in range(3):
            x = n*500
            ring = [(x,0), (x+200,0), (x+200,100+n), (x,100+n)]
            area = 200*(100+n)
            tag = dict(anchor=(x+100,50), areaSquareMeters=round(area*(scale/1000)**2,1), areaSourceIds=[str(n)])
            annotations.append(tag)
            primitives.append(dict(id=str(n),layer="Net area", shape=dict(kind="text",at=tag["anchor"])))
            source = [f"r{n}-{i}" for i in range(4)]
            for key, a, b in zip(source,ring,ring[1:]+ring[:1]):
                primitives.append(dict(id=key, layer="Net area", shape=dict(kind="line",start=a,end=b)))
            data.append(dict(id=f"n{n}", requiresReview=True, polygon=ring, boundarySourceIds=source,
                             areaDrawingUnitsSquared=area, netAreaSquareMeters=area*(scale/1000)**2,
                             areaSourceIds=tag["areaSourceIds"], printedAreaSquareMeters=tag["areaSquareMeters"],
                             millimetersPerDrawingUnit=scale, scaleSourceIds=["ratio"]))
        report = dict(rooms=[],sourceNetAreas=data)
        self.assertFalse(measured_areas(report,annotations,primitives))
        for patch in [dict(netAreaSquareMeters=1.), dict(millimetersPerDrawingUnit=1.),
                      dict(areaSourceIds=["1"]), dict(polygon=[(1,0),*data[0]["polygon"][1:]]),
                      dict(scaleBasis="NativeArchitecturalDimensions",scaleDimensionCount=10),
                      dict(roomId="fake")]:
            altered = deepcopy(report)
            altered["sourceNetAreas"][0].update(patch)
            self.assertTrue(measured_areas(altered,annotations,primitives))
        primitives[0]["shape"]["value"]="1:100"
        self.assertTrue(measured_areas(report,annotations,primitives))
        primitives[0]["shape"] = dict(kind="line",start=(1,0),end=(1,2))
        self.assertTrue(measured_areas(report,annotations,primitives))
        self.assertFalse(measured_areas(report,annotations,primitives,["ratio"]))
        competing = dict(anchor=(10,20),areaSourceIds=["other"])
        self.assertTrue(measured_areas(report,annotations+[competing],primitives,["ratio"]))

    def test_mixed_strips_require_whole_columns_and_two_floor_witnesses(self):
        width = 220
        profile = [239,230,117]+[142]*8+[78]
        def patch(y,ascending):
            levels = profile if ascending else profile[::-1]
            return dict(bounds=[100,y,320,y+12],luma=[l for l in levels for _ in range(width)],
                        neutralInk=[l<180 for l in levels for _ in range(width)])
        def primitive(k,kind,**fields):
            return dict(id=k,shape=dict(kind=kind,**fields))
        def pt(x,y):
            return dict(x=x,y=y)
        ink = [primitive("im","image",min=(0,0),max=(500,500))]
        tags = []
        for k,x in [("A",50),("B",390)]:
            tags.append(dict(labelSourceId=k,areaSourceIds=[k+"2"],anchor=(x,140),areaSquareMeters=64))
            ink.extend([primitive(k,"text",value=k,at=(x,130)),primitive(k+"2","text",value="64 m²",at=(x,140))])
        rail_ids,bands = [],[]
        for y in [25,265]:
            ids = [str(t) for t in (y-5,y+5)]
            for k in ids:
                ink.append(primitive(k,"line",start=(100,int(k)),end=(320,int(k))))
            rail_ids.extend(ids)
            bands.append(dict(start=pt(100,y),end=pt(320,y),faceSourceIds=ids,thickness=10,widthPixels=10,
                              darkFraction=1.,meanLuma=140,boundaryCoverage=[1,1]))
        rows = [dict(bandIndex=0,oppositeIndex=1,patch=patch(20,False)),
                dict(bandIndex=1,oppositeIndex=0,patch=patch(258,True))]
        info = dict(renderWidth=500,renderHeight=500,route="mixed",analysisRevision=2,threshold=174,
                    sourceImageIds=["im"],rasterSourceIds=rail_ids,bands=bands,rasterParallelStrips=rows)
        raw = dict(width=500,height=500,pdfInput=info,roomAnnotations=tags,primitives=ink,walls=[])
        page = dict(walls=[],barriers=[])
        self.assertFalse(parallel_strips(page,raw))
        self.assertTrue(parallel_strips(page,dict(raw,roomAnnotations=tags[:1])))
        self.assertTrue(parallel_strips(page,dict(raw,pdfInput=dict(info,rasterParallelStrips=rows[:1]))))
        light = [val for val in profile[:1:-1] for _ in range(50)]
        body = dict(bounds=[330,20,380,30],luma=light,neutralInk=[True]*len(light))
        continuation = dict(bandIndex=0,oppositeIndex=1,bodyOnly=True,patch=body)
        extended = dict(raw,pdfInput=dict(info,rasterParallelStrips=rows+[continuation]))
        self.assertFalse(parallel_strips(page,extended))
        reversed_rows = dict(info,rasterParallelStrips=[continuation]+rows)
        self.assertTrue(parallel_strips(page,dict(raw,pdfInput=reversed_rows)))
        self.assertTrue(parallel_strips(page,dict(raw,pdfInput=dict(info,rasterParallelStrips=[rows[1],continuation]))))
        light[233] += 13
        self.assertTrue(parallel_strips(page,extended))
        light[233] -= 13
        body["neutralInk"][201] = False
        self.assertTrue(parallel_strips(page,extended))
        for coord in (17,4*width,9*width+37):
            damaged = deepcopy(raw)
            damaged["pdfInput"]["rasterParallelStrips"][0]["patch"]["luma"][coord]=255
            self.assertTrue(parallel_strips(page,damaged))
        rows[1]["patch"]["neutralInk"][6*width]=False
        self.assertTrue(parallel_strips(page,raw))

    def test_painted_return_requires_signed_swing_and_both_jambs(self):
        shapes = dict(
            arc=dict(kind="arc",radius=36.,sweep=1.5708,center=(2,0)),
            leaf=dict(kind="line",start=(2,0),end=(2,36)),
            mark=dict(kind="text",at=(18,22),value="ID"),
            size=dict(kind="text",at=(18,12),value="10 x 21"),
            left=dict(kind="line",start=(0,-2),end=(0,2)),
            right=dict(kind="line",start=(40,-2),end=(40,2)))
        ink = {k:dict(layer="Wall",shape=v) for k,v in shapes.items()}
        swing = dict(arcSourceId="arc",hinge=(2,0),openLeafSourceIds=["leaf"],openTip=(2,36),closedTip=(38,0))
        door = dict(sourceIds=list(ink),kind="Door",operation="Hinged",swingObservations=[swing],hinge=(2,0))
        def valid():
            return signed_return(door,((0,0),(40,0)),ink,4.)
        self.assertTrue(valid())
        for k in ink:
            door["sourceIds"] = [i for i in ink if i!=k]
            self.assertFalse(valid())
        door["sourceIds"] = list(ink)
        shapes["mark"]["value"]="V"
        self.assertFalse(valid())
        shapes["mark"]["value"]="ID"
        shapes["arc"]["radius"]=16.
        self.assertFalse(valid())

    def test_exterior_finish_needs_complete_cap_and_supported_service_layer(self):
        stem = dict(wallId="a",sourceIds=["left","right"])
        host = dict(wallId="b",sourceIds=["face"],decision=dict(supportSourceIds=["core","service"]))
        def line(a,b):
            return dict(kind="line",start=a,end=b)
        barriers = dict(a=dict(thickness=4,spans=[line((-10,0),(0,0))]),
                        b=dict(thickness=8,spans=[line((7,-10),(7,10))]))
        ink = {k:dict(layer="partition",shape=line((-10,y),(0,y))) for k,y in [("left",-2),("right",2)]}
        ink["cap"] = dict(layer="partition",shape=line((0,-2),(0,2)))
        for k,x in [("tip",0), ("back",.5), ("face",3)]:
            ink[k] = dict(layer="facade",shape=line((x,-10),(x,10)))
        def tile(a,b):
            return dict(layer="facade",across=(b-a,0),outline=[(a,-10),(b,-10),(b,10),(a,10)])
        tiles = dict(core=tile(3,11),service=tile(.5,3))
        source = list(ink)+list(tiles)
        def valid(ids):
            return finish_contact(((0,0),(7,0)),ids,stem,host,barriers,ink,tiles)
        self.assertTrue(valid(source))
        for key in source:
            self.assertFalse(valid([k for k in source if k!=key]))
        ink["cap"]["shape"]["end"] = (0,1)
        self.assertFalse(valid(source))
        ink["cap"]["shape"]["end"] = (0,2)
        tiles["service"]["outline"][0]=(.5,-1)
        self.assertFalse(valid(source))

    def test_offset_requires_unique_room_and_aligned_adjacent_title(self):
        tag = dict(anchor=(-8,45),label="Hall",labelSourceId="name",areaSourceIds=["area"])
        row = dict(roomId="r",label="Hall",labelSourceId="name",annotationBasis="AlignedOffsetPairInSingleRoom")
        ink = dict(name=dict(layer="Floor",shape=dict(kind="text",at=(-8,31),value="Hall",height=15)),
                   area=dict(layer="Floor",shape=dict(kind="text",at=(-8,45),value="8",height=8)))
        poly = [(0,0),(80,0),(80,100),(0,100)]
        rooms = dict(r=dict(polygon=[(-12,-2),(82,-2),(82,102),(-12,102)]))
        def valid(tags=None):
            return offset_area(row,tag,poly,ink,rooms,tags or [tag],"Floor")
        self.assertTrue(valid())
        self.assertFalse(valid([tag,dict(anchor=(10,10))]))
        rooms["other"]=rooms["r"]
        self.assertFalse(valid())
        del rooms["other"]
        ink["name"]["shape"]["at"]=(-7,31)
        self.assertFalse(valid())
        ink["name"]["shape"]["at"]=(-8,31)
        ink["name"]["layer"]="Furniture"
        self.assertFalse(valid())

    def test_raster_frame_is_review_only_and_needs_profile_and_visible_stock(self):
        h, w = 38, 119
        light = [245]*(h*w)
        for i in range(h*w):
            x,y = i%w, i//w
            if x <= 9 or x >= 109:
                light[i] = 65
            elif y in (4, 13, 18, 23, 33):
                light[i] = 121
        patch = dict(bounds=[1,1,120,39], luma=light, neutralInk=[v<130 for v in light])
        frame = dict(vertical=False,caps=[10,110],cross=[5,35],patch=patch)
        ink = {"img":dict(shape=dict(kind="image",min=(0,0),max=(150,50)))}
        info = dict(renderWidth=150,renderHeight=50,threshold=174,sourceImageIds=["img"],rasterWindowFrames=[frame])
        window = dict(kind="Window",operation="Unknown",id="w",evidence="RasterWindowFrame",requiresReview=True,
                      sourceIds=["img"],start=(12,20),end=(108,20))
        raw = dict(pdfInput=info,openings=[window],width=150,height=50)
        page = dict(openings=[dict(window,placementHostWallIds=[])])
        self.assertFalse(raster_windows(page,raw,ink,[],{}))
        doubled=deepcopy(raw)
        doubled["pdfInput"]["rasterWindowFrames"].append(deepcopy(frame))
        self.assertTrue(raster_windows(page,doubled,ink,[],{}))
        for patch in [dict(placementHostWallIds=["left"]),dict(placementThreshold=window),dict(start=(13,20)),
                      dict(kind="Door"),dict(requiresReview=False)]:
            bad = dict(openings=[dict(window,**patch)])
            self.assertTrue(raster_windows(bad,raw,ink,[],{}))
        self.assertTrue(raster_windows(page,raw,ink,[],{"w":[]}))
        self.assertTrue(raster_windows(page,raw,ink,[("wall",[(40,7),(60,7),(60,9),(40,9)])],{}))
        for spot in [4*w+9, 23*w+109]:
            damaged = deepcopy(raw)
            damaged["pdfInput"]["rasterWindowFrames"][0]["patch"]["luma"][spot]=245
            self.assertTrue(raster_windows(page,damaged,ink,[],{}))
        thick = deepcopy(raw)
        pixels = thick["pdfInput"]["rasterWindowFrames"][0]["patch"]["luma"]
        for j in range(4,34):
            pixels[j*w+10:j*w+12] = [80,80]
        self.assertTrue(raster_windows(page,thick,ink,[],{}))
        thick["openings"][0]["start"] = (13,20)
        self.assertFalse(raster_windows(dict(openings=thick["openings"]),thick,ink,[],{}))
        damaged = deepcopy(raw)
        pixels = damaged["pdfInput"]["rasterWindowFrames"][0]["patch"]["luma"]
        pixels[18*w+19:18*w+42] = [245]*23
        self.assertTrue(raster_windows(page,damaged,ink,[],{}))
        for i in range(18*w,19*w):
            light[i]=245
        self.assertTrue(raster_windows(page,raw,ink,[],{}))

    def test_source_area_name_requires_its_own_layer_anchor_and_unambiguous_row(self):
        poly = [(0, 0), (6, 0), (6, 9), (0, 9)]
        tag = dict(label="Shelf", labelSourceId="sketch", anchor=(2, 4), areaSquareMeters=2., areaSourceIds=["m"])
        net = dict(id="n", roomId="r", requiresReview=True, polygon=poly, boundarySourceIds=list("abcd"),
                   areaSourceIds=["m"], printedAreaSquareMeters=2., netAreaSquareMeters=2.01,
                   labelSourceId="text", label="Storage")
        room = dict(id="r", polygon=poly, netAreaId="n", netAreaSquareMeters=2.01)
        outline = [dict(id=k, layer="area", shape=dict(kind="line", start=p, end=q))
                   for k, p, q in zip("abcd", poly, poly[1:]+poly[:1])]
        area = dict(id="m", layer="area", shape=dict(kind="text", at=(2, 4), height=1., value="2.0 m²"))
        label = dict(id="text", layer="area", shape=dict(kind="text", at=(2, 2.6), height=1., value="Storage"))
        sketch = dict(label, id="sketch", layer="notes", shape=dict(label["shape"], value="Shelf"))
        ink = [area, label, sketch, *outline]
        self.assertEqual(net_floor_label(room, tag, [net], ink), ("text", "Storage"))
        for other in [dict(tag, anchor=(3,4)), dict(tag, anchor=(-1,4)), dict(tag, areaSourceIds=["sketch"])]:
            self.assertIsNone(net_floor_label(room, other, [net], ink))
        for candidate in [dict(net, label="Shelf", labelSourceId="sketch"), dict(net, boundarySourceIds=list("acbd")),
                          dict(net, roomId="other"), dict(net, printedAreaSquareMeters=3.)]:
            self.assertIsNone(net_floor_label(room, tag, [candidate], ink))
        for altered in [ink+[dict(label, id="other")], [area, dict(label, layer="notes"), *outline],
                        [area, label, dict(sketch, layer="area"), *outline], ink[:-1]]:
            self.assertIsNone(net_floor_label(room, tag, [net], altered))

    def test_bound_raster_frame_requires_distinct_rough_and_active_jambs(self):
        ink = {"r": dict(shape=dict(kind="image"))}
        hinge = (4.5, 3.5)
        swing = dict(openTip=(4.5, 9.5), hinge=hinge, arcSourceId="r")
        door = dict(id="d", kind="Door", operation="Hinged", evidence="RasterFiniteHingedDoor",
                    start=(5, 3), end=(11, 3), sourceIds=["r"], hinge=hinge, swingObservations=[swing])
        row = dict(door, placementThreshold=dict(start=(3, 3), end=(13, 3)))
        marks = [1 <= i//16 < 5 and i%16 in (2, 4, 11, 13) for i in range(192)]
        patch = dict(bounds=[0, 0, 16, 12], neutralInk=marks, luma=[40 if v else 230 for v in marks])
        frame = dict(vertical=False, roughJambs=[3, 13], activeJambs=[5, 11], cross=[1, 5],
                     hingeAtHigh=False, opensHigh=True, leaf=[4, 9], patch=patch)
        raw = dict(openings=[door], width=16, height=12, pdfInput=dict(
            renderWidth=16, renderHeight=12, sourceImageIds=["r"], rasterFramedDoors=[frame]))
        self.assertTrue(raster_frame(row, raw, ink))
        for change in [dict(roughJambs=[3, 14]), dict(activeJambs=[5, 10]), dict(hingeAtHigh=True),
                       dict(patch=dict(patch, neutralInk=[False]*192)), dict(patch=dict(patch, luma=[]))]:
            candidate = deepcopy(raw)
            candidate["pdfInput"]["rasterFramedDoors"][0].update(change)
            self.assertFalse(raster_frame(row, candidate, ink))
        raw["pdfInput"]["rasterFramedDoors"].append(frame)
        self.assertFalse(raster_frame(row, raw, ink))

    def test_insulated_return_uses_complete_prior_cap_with_offset_at_both_ends(self):
        page, old, raw = short_swing()
        door = page["openings"][0]
        door.update(evidence="FiniteJambSwing", hostWallId="face", hostWallIds=["face", "leaf"],
                    start=(3, .1), end=(7, .1), physicalJambs=dict(
                        revision=3, originalStart=(3.1, .1), originalEnd=(6.9, .1),
                        sourceLayer="walls", hostWallId="face", railSourceIds=["a", "b"],
                        capSourceIds=["left", "right"]))
        for x, name in [(3, "left"), (7, "right")]:
            q = next(item for item in raw["primitives"] if item["id"] == name)
            q["shape"].update(start=(x, -.4), end=(x, .6))
        for y, name in [(-.4, "a"), (.6, "b")]:
            raw["primitives"].append(dict(id=name, layer="walls",
                                          shape=dict(kind="line", start=(3, y), end=(7, y))))
        raw["openings"] = [{k: v for k, v in door.items() if not k.startswith("placement")}]
        old["openings"] = [dict(deepcopy(raw["openings"][0]), placementHostWallIds=[])]
        for i, d in enumerate(raw["placementDecisions"]):
            d.update(reason="source_bounded_insulated_partition", supportWallIds=["w2"] if not i else ["face"])
            page["walls"][i]["decision"] = deepcopy(d)
        self.assertFalse(selected_graph(page, raw=raw)["errors"])
        self.assertFalse(hosted_openings(page, old, raw)["errors"])
        old["openings"][0]["physicalJambs"]["originalStart"] = (3, .1)
        self.assertTrue(hosted_openings(page, old, raw)["errors"])
        raw["primitives"][1]["shape"]["end"] = (3, .59)
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_short_pocket_inset_heel_requires_the_corresponding_receipt(self):
        page, old, raw = split_pocket()
        raw["primitives"][1]["shape"]["points"][1:3] = [(18+8/3, -2), (18+8/3, 2)]
        self.assertTrue(selected_graph(page, raw=raw)["errors"])
        raw["shortPocketCuts"] = [dict(stockSourceId="paint", visibleRails=True, insetHeel=True,
                                       chase=[(9, -1), (18, -1), (18, 1), (9, 1)],
                                       rough=[(0, -2), (10, -2), (10, 2), (0, 2)])]
        self.assertFalse(selected_graph(page, raw=raw)["errors"])
        self.assertFalse(hosted_openings(page, dict(openings=[]), raw)["errors"])
        raw["shortPocketCuts"][0]["visibleRails"] = False
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_split_jamb_requires_four_distinct_nonmaterial_contacts(self):
        for glazed in (True, False):
            page, old, raw = split_pocket(glazed)
            self.assertFalse(selected_graph(page, raw=raw)["errors"])
            audit = hosted_openings(page, old, raw)
            self.assertFalse(audit["errors"])
            self.assertEqual(audit["endpointSupport"], {"d": ["direct", "contact"]})
            self.assertTrue(selected_graph(page)["errors"])
            for patch in (dict(startNodeId="2"), dict(endNodeId="5"), dict(contributesWallMaterial=True),
                          dict(sourceIds=[]), dict(connectionId="portal"), dict(materialWallIds=["L", "B"])):
                altered = deepcopy(page)
                altered["wallGraph"]["edges"][-1].update(patch)
                self.assertTrue(selected_graph(altered, raw=raw)["errors"], patch)
                self.assertTrue(hosted_openings(altered, old, raw)["errors"], patch)
            page["wallGraph"]["edges"].pop()
            self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_split_jamb_rejects_filled_chase_and_shortened_source_stroke(self):
        for glazed in (True, False):
            page, old, raw = split_pocket(glazed)
            old["openings"][0]["end"] = (9, 0)
            self.assertTrue(hosted_openings(page, old, raw)["errors"])
            if glazed:
                next(p for p in raw["primitives"] if p["id"] == "v")["shape"]["end"] = (17, -1)
            else:
                del next(p for p in raw["primitives"] if p["id"] == "paint")["shape"]["points"][4:]
            self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_split_jamb_rejects_obstruction_outside_door_axis(self):
        for x in (2, 12):
            page, old, raw = split_pocket()
            page["barriers"].append(dict(wallId="other", requiresReview=False, thickness=.3,
                                          thicknessKnown=True, spans=[dict(start=(x, .5), end=(x+1, .5))]))
            self.assertTrue(hosted_openings(page, old, raw)["errors"])

    def test_short_swing_uses_both_painted_ends_without_an_exterior_link(self):
        page, old, raw = short_swing()
        self.assertEqual(selected_graph(page, raw=raw)["errors"], [])
        checks = hosted_openings(page, old, raw)
        self.assertEqual(checks["errors"], [])
        self.assertEqual(checks["gainedByKind"], {"Door": 1})
        self.assertEqual(checks["endpointSupport"], {"door": ["direct", "direct"]})
        self.assertTrue(selected_graph(page)["errors"])
        old["openings"][0]["end"] = (6.8, 0)
        self.assertTrue(hosted_openings(page, old, raw)["errors"])

    def test_short_swing_rejects_substituted_links_and_broken_source(self):
        for edit in (
            lambda p, s: p["wallGraph"]["edges"][1]["materialWallIds"].reverse(),
            lambda p, s: p["wallGraph"]["edges"][1].update(contributesWallMaterial=True),
            lambda p, s: p["openings"][0]["placementThreshold"].update(start=(3.1, 0)),
            lambda p, s: s["primitives"][1]["shape"].update(end=(3, .2)),
            lambda p, s: s["primitives"][2]["shape"]["points"].__setitem__(0, (2.9, -.4)),
            lambda p, s: s["primitives"][0]["shape"].update(kind="line"),
            lambda p, s: s["placementPaintIds"].pop(),
            lambda p, s: s["placementDecisions"][1].update(openingIds=[]),
            lambda p, s: s["openings"][0].update(start=(3.15, 0)),
        ):
            page, old, raw = short_swing()
            edit(page, raw)
            self.assertTrue(selected_graph(page, raw=raw)["errors"])
            self.assertTrue(hosted_openings(page, old, raw)["errors"])

    def test_paint_contact_needs_incident_owners_and_continuous_full_width_ink(self):
        page, raw = painted_tee()
        self.assertEqual(selected_graph(page, raw=raw)["errors"], [])
        self.assertIn("paint contacts require native source evidence", selected_graph(page)["errors"])
        for fields in [dict(materialWallIds=["host", "stem"]), dict(contributesWallMaterial=True),
                       dict(wallIds=["stem"]), dict(sourceIds=["s", "h", "lower"]),
                       dict(sourceIds=["s", "h", "unknown"])]:
            broken = deepcopy(page)
            broken["wallGraph"]["edges"][-1].update(fields)
            self.assertTrue(selected_graph(broken, raw=raw)["errors"])
        for lower in [[(-.5, 2.), (.4, 2.), (.4, 2.5), (-.5, 2.5)],
                      [(-.5, 2.), (.5, 2.), (.5, 2.4), (-.5, 2.4)]]:
            altered = deepcopy(raw)
            altered["primitives"][2]["shape"]["points"] = lower
            self.assertTrue(selected_graph(page, raw=altered)["errors"])
        raw["openings"] = [dict(start=(.35, 2.1), end=(2., 2.1))]
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_overlapping_facing_requires_an_exact_stroked_cap(self):
        page, raw = painted_tee()
        raw["primitives"][2]["shape"]["points"][:2] = [(-.5, 1.9), (.5, 1.9)]
        self.assertTrue(selected_graph(page, raw=raw)["errors"])
        page["wallGraph"]["edges"][-1]["sourceIds"].append("cap")
        cap = dict(id="cap", layer="walls", strokeWidth=.15,
                   shape=dict(kind="line", start=(-.5, 2.), end=(.5, 2.)))
        raw["primitives"].append(cap)
        self.assertEqual(selected_graph(page, raw=raw)["errors"], [])
        cap["shape"]["end"] = (.49, 2.)
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_paint_contact_rejects_different_native_owner_or_crossing_contact(self):
        page, raw = painted_tee()
        raw["walls"][0]["sourceIds"] = ["lower"]
        self.assertTrue(selected_graph(page, raw=raw)["errors"])
        raw["walls"][0]["sourceIds"] = ["s"]
        raw["exteriorConnections"] = dict(nodes=[dict(id="a", position=(-1., 2.5)),
                                                 dict(id="b", position=(1., 2.5))],
                                          edges=[dict(startNodeId="a", endNodeId="b",
                                                      kind="MaterialContact", wallIds=[])])
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_visible_remnant_must_stay_inside_its_own_paint(self):
        page, raw = painted_tee()
        raw["placementPaintIds"].remove("s")
        self.assertTrue(selected_graph(page, raw=raw)["errors"])
        outline = list(raw["primitives"][0]["shape"]["points"])
        raw["placementPaintRemainders"] = [dict(sourceId="s", outline=outline)]
        self.assertEqual(selected_graph(page, raw=raw)["errors"], [])
        outline[:2] = [(-.5, -1.), (.5, -1.)]
        self.assertTrue(selected_graph(page, raw=raw)["errors"])

    def test_graph_finds_missing_and_off_axis_edges_and_degree_errors(self):
        page = packet()
        graph = page["wallGraph"]
        self.assertEqual(selected_graph(page)["axisStatus"], {"exact": 5})
        self.assertEqual(selected_graph(page)["errors"], [])
        graph["nodes"][0]["position"] = (.2, 0)
        self.assertEqual(selected_graph(page)["mismatches"], {"w0": "solid_mismatch", "w5": "off_axis_edge"})
        graph["edges"].pop()
        self.assertEqual(selected_graph(page)["missing"], ["w5"])
        self.assertIn("node 0 incidence", selected_graph(page)["errors"])

    def test_a_repeated_piece_and_an_unmarked_cut_cannot_pass(self):
        wall = dict(centerLine=dict(start=[0, 0], end=[10, 0]),
                    openingIntervals=[dict(openingId="pane", start=.3, end=.7)])
        barrier = dict(spans=[dict(start=[0, 0], end=[3, 0]), dict(start=[7, 0], end=[10, 0])])
        edges = [(((0, 0), (3, 0)), []), (((3, 0), (7, 0)), ["frame"]), (((7, 0), (10, 0)), [])]
        verify = lambda parts: check_axis(wall, barrier, parts, {"pane": "frame"})
        self.assertEqual(verify(edges), "exact")
        self.assertEqual(verify(edges+[edges[0]]), "solid_mismatch")
        self.assertEqual(verify(edges[::2]), "portal_mismatch")

    def test_host_order_and_physical_intrusion_are_independent_of_marker_geometry(self):
        page, before = packet(), packet()
        before["openings"][0]["placementHostWallIds"] = []
        before["openings"][0].pop("placementThreshold")
        self.assertEqual(hosted_openings(page, before)["errors"], [])
        page["openings"][0]["placementHostWallIds"].reverse()
        self.assertEqual(len(hosted_openings(page, before)["errors"]), 2)
        page["openings"][0]["placementHostWallIds"].reverse()
        page["barriers"][0]["junctionMaterial"] = [dict(outline=[[4,-1], [6,-1], [6,1], [4,1]])]
        self.assertEqual(hosted_openings(page, before)["errors"], ["door blocked by w0"])

    def test_room_boundary_door_side_and_annotation_checked(self):
        page = packet()
        report = page["placementRoomReconstruction"]
        self.assertEqual(placement_rooms(page, [])["errors"], [])
        report["doorConnections"][0]["sides"].reverse()
        self.assertIn("door wrong side for room", placement_rooms(page, [])["errors"])
        report["rooms"][0]["areaDrawingUnitsSquared"] = 2.
        result = placement_rooms(page, [dict(anchor=(5., 1.), label="Kitchen", areaSquareMeters=4.)])
        self.assertIn("room area", result["errors"])
        self.assertIn("room annotation mismatch", result["errors"])

    def test_corridor_door_replays_original_lane_and_finds_each_host_by_incidence(self):
        page = packet()
        door = page["openings"][0]
        door.update(evidence="FiniteJambSwing", hostWallId="observed", hostWallIds=["observed", "leaf"])
        old = deepcopy(page)
        old["openings"][0].update(placementHostWallIds=[])
        door.update(physicalJambs=dict(revision=3, originalStart=door["start"], originalEnd=door["end"],
                                      hostWallId="observed", sourceLayer="walls",
                                      railSourceIds=["a", "b"], capSourceIds=["c", "d"]),
                    start=(3,0), end=(7,0), placementHostWallIds=["w2","w0"])
        page["exteriorConnections"]["edges"][1]["evidence"] = FRAMED
        page["wallGraph"]["edges"][1]["materialWallIds"] = ["w2","w0"]
        raw = dict(primitives=[dict(id=k, layer="walls", shape=dict(kind="line", start=a,end=b))
                               for k, a, b in [("a",(3,-.5),(7,-.5)),("b",(3,.5),(7,.5)),
                                               ("c",(3,-.5),(3,.5)),("d",(7,.5),(7,-.5))]])
        self.assertFalse(hosted_openings(page, old, raw)["errors"])
        for field, wrong in [("originalEnd",(7,0)),("revision",1),("railSourceIds",["a","d"])]:
            bad = deepcopy(page)
            bad["openings"][0]["physicalJambs"][field] = wrong
            self.assertTrue(hosted_openings(bad,old,raw)["errors"])
        truncated = deepcopy(raw)
        truncated["primitives"][2]["shape"]["end"] = (3, .2)
        self.assertTrue(hosted_openings(page, old, truncated)["errors"])
        other = deepcopy(page)
        other["openings"][0]["sourceIds"] = ["replacement"]
        self.assertTrue(hosted_openings(other, old, raw)["errors"])
        page["exteriorConnections"]["edges"][0]["wallIds"] = ["w2"]
        self.assertTrue(hosted_openings(page,old,raw)["errors"])

    def test_existing_rebated_swing_keeps_both_original_and_measured_cuts(self):
        page = packet()
        door = page["openings"][0]
        door.update(evidence="FiniteJambSwing", hostWallId="lane", hostWallIds=["lane"],
                    physicalJambs=dict(revision=2, originalStart=[3.2, .1], originalEnd=[6.8, .1],
                                       sourceLayer="walls", hostWallId="lane",
                                       railSourceIds=["a", "b"], capSourceIds=["c", "d"]))
        old = deepcopy(page)
        old["openings"][0]["placementHostWallIds"] = []
        page["exteriorConnections"]["edges"][1]["evidence"] = FRAMED
        page["wallGraph"]["edges"][1]["materialWallIds"] = ["w2", "w0"]
        self.assertFalse(hosted_openings(page, old)["errors"])
        door["physicalJambs"]["originalEnd"] = [7, 0]
        self.assertTrue(hosted_openings(page, old)["errors"])

    def test_batt_window_requires_two_walls_and_a_clear_matching_portal(self):
        page = packet()
        page["openings"][0].update(kind="Window", evidence="FiniteWindowAssembly")
        old = deepcopy(page)
        old["openings"][0]["placementHostWallIds"] = []
        page["exteriorConnections"]["edges"][1].update(kind="WindowThreshold",evidence=BATT)
        page["wallGraph"]["edges"][1].update(connectionKind="WindowThreshold",materialWallIds=["w0","w2"])
        self.assertFalse(hosted_openings(page,old)["errors"])
        page["wallGraph"]["edges"][1]["contributesWallMaterial"]=True
        self.assertTrue(hosted_openings(page,old)["errors"])

    def test_corner_requires_both_clear_returns_and_two_real_terminal_walls(self):
        page = corner_windows()
        before = dict(openings=[])
        self.assertFalse(hosted_openings(page, before)["errors"])
        for i, field, wrong in [(5,"evidence","unproved"),(2,"addsWallMaterial",True),
                                (5,"openingIds",["wide"]),(3,"wallIds",["left"]),
                                (4,"contributesWallMaterial",True),(4,"sourceIds",[])]:
            bad = deepcopy(page)
            bad["exteriorConnections"]["edges"][i][field]=wrong
            self.assertTrue(hosted_openings(bad,before)["errors"])
        split = deepcopy(page)
        split["wallGraph"]["nodes"].append(dict(id="detached", position=(0,0)))
        split["wallGraph"]["edges"][2]["endNodeId"] = "detached"
        self.assertTrue(hosted_openings(split, before)["errors"])
        page["wallGraph"]["edges"].pop()
        self.assertTrue(hosted_openings(page,before)["errors"])

    def test_duplicate_room_without_tags_cannot_be_counted_twice(self):
        page = packet()
        rooms = page["placementRoomReconstruction"]["rooms"]
        rooms.append(dict(rooms[0], id="duplicate"))
        self.assertIn("duplicate overlapping rooms", placement_rooms(page, [])["errors"])

    def test_only_unique_nearby_text_inside_the_floor_can_supply_a_missing_label(self):
        ring = [(0, 0), (10, 0), (10, 8), (0, 8)]
        tag = dict(anchor=[5., 5.], areaSourceIds=["m"], floorFootprint=dict(polygon=ring))
        area = dict(id="m", layer="area", shape=dict(kind="text", at=tag["anchor"], value="8", height=1.))
        name = dict(id="n", layer="area", shape=dict(kind="text", at=[4., 4.], value="Office", height=1.))
        self.assertEqual(footprint_label(tag, ring, [area, name]), ("n", "Office"))
        self.assertIsNone(footprint_label(tag, ring, [area, name, dict(name, id="other")]))
        self.assertIsNone(footprint_label(tag, ring, [area, dict(name, layer="furniture")]))

    def test_a_solid_crossing_a_previously_hosted_door_still_fails(self):
        page = packet()
        before = deepcopy(page)
        page["barriers"][0]["junctionMaterial"] = [dict(outline=[[4,-1], [6,-1], [6,1], [4,1]])]
        results = hosted_openings(page, before)
        self.assertEqual(results["errors"], ["door blocked by w0"])
        self.assertEqual(results["checkedPortalSegments"], 1)

    def test_area_outlier_requires_four_independent_readings(self):
        rooms = {str(i): dict(printedAreaSquareMeters=5., areaDrawingUnitsSquared=area, areaSourceIds=[str(i)])
                 for i, area in enumerate((302, 300, 310, 1550))}
        self.assertEqual(area_outliers(rooms)["3"], "ReviewAreaOutlier")
        rooms["3"]["areaSourceIds"] = ["1"]
        self.assertEqual(area_outliers(rooms), {})


if __name__ == "__main__":
    unittest.main()
