"""Hand measurements for the independent geometry gate. No scanner is needed."""
from contextlib import redirect_stderr
from hashlib import sha256
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from score_geometry import main, score_page, summarize, VERSION


def line(k, x0=0, x1=100, y=10, t=4):
    return dict(id=k, start=[x0, y], end=[x1, y], thickness=t)


def barrier(segment):
    return dict(wallId=segment['id'], thicknessKnown=True, thickness=segment['thickness'],
                spans=[dict(start=segment['start'], end=segment['end'])])


def box(x=0, y=0, w=100, h=100):
    return [(x,y), (x+w,y), (x+w,y+h), (x,y+h)]


def sample(**values):
    return dict(schema=VERSION, sourceId='sample', sourceSha256='a'*64, page=1,
                scope='exhaustive', **values)


def score(truth, spans=(), *, detected=None, packet=None, material=None, **placement):
    scan = dict(pageNumber=1, walls=list(spans if detected is None else detected))
    if packet:
        scan.update(packet)
    placed = dict(pageNumber=1, barriers=list(map(barrier, spans)), openings=[])
    placed.update(placement)
    return score_page(truth, scan, placed, material)


class Walls(unittest.TestCase):
    def test_cut_and_reversal(self):
        source = sample(walls=[dict(line('s'), cuts=[[[40,10],[60,10]]])])
        row = score(source, [line('A', 40, 0), line('B', 60, 100)])
        placed = row['walls']['ready']
        self.assertTrue(row['passed'])
        self.assertEqual((placed['marks'], placed['intervals'], placed['matched']), (1, 2, 2))
        self.assertEqual((placed['covered'], placed['length']), (80,80))
        self.assertEqual(placed['precision'], 1)

    def test_duplicate_rejected_and_coverage_clipped(self):
        source = sample(walls=[line('s')])
        row = score(source, [line('A'), line('B')])
        self.assertFalse(row['passed'])
        p = row['walls']['ready']
        self.assertEqual((p['fraction'], p['precision'], p['recall']), (1,.5,1))
        self.assertEqual((p['duplicates'], p['unmatched']), (1,1))
        self.assertEqual(row['falseMaterial']['area'], 400)
        p = score(source, [line('A', -10, 30),line('B',20,70)])['walls']['ready']
        self.assertEqual((p['covered'], p['passed']), (70,0))

    def test_huge_false_wall(self):
        row = score(sample(walls=[line('s')]), [line('A', -450,550)])
        self.assertFalse(row['passed'])
        self.assertEqual(row['walls']['ready']['matched'], 0)
        self.assertEqual(row['walls']['ready']['covered'], 100)
        damage = row['falseMaterial']
        self.assertEqual((damage['count'],damage['length'],damage['area']), (1,900,3600))
        self.assertEqual(damage['worst']['id'], 'A')

    def test_partial_and_uncertain_do_not_convert_unmarked_walls_to_errors(self):
        extra = line('unlabeled', y=40)
        for t in [dict(sample(walls=[line('s')]),scope='partial'),
                  sample(walls=[line('s'), dict(extra, uncertain=True)])]:
            r = score(t, [line('A'),extra])
            self.assertTrue(r['passed'])
            self.assertIsNone(r['walls']['ready']['precision'])
            self.assertIsNone(r['walls']['ready']['unmatched'])
            self.assertIsNone(r['rooms']['recall'])
            self.assertIsNone(r['falseMaterial']['area'])
        # Two unrelated coincident lines outside the marked region are unassessed.
        t = dict(sample(walls=[line('s')]), scope='partial')
        r = score(t, [line('A'), extra, line('other', y=40)])
        self.assertTrue(r['passed'])
        self.assertIsNone(r['falseMaterial']['count'])

    def test_crossing_material_is_not_a_duplicate(self):
        h = line('wide')
        v = dict(id='upright',start=[50,4],end=[50,16],thickness=4)
        r = score(sample(walls=[h,v]), [h,v])
        self.assertTrue(r['passed'])
        self.assertEqual((r['falseMaterial']['area'],r['walls']['ready']['duplicates']), (0,0))

    def test_curve_cannot_receive_chord_credit(self):
        w = dict(line('arc'), curve=dict(center=[50,10], radius=50, startAngle=0, sweep=3.14159))
        r = score(sample(walls=[line('s')]), detected=[w])
        self.assertEqual(r['walls']['detected']['covered'], 0)
        self.assertEqual(r['walls']['detected']['unmatchedIds'], ['arc'])

    def test_unknown_shape_requires_evidence(self):
        with self.assertRaises(ValueError):
            score(sample(walls=[dict(line('w'),uncertain=True)]))
        with self.assertRaises(ValueError):
            score(sample(walls=[dict(line('w'),cuts=[[[10,10],[50,12]]])]))

    def test_wrong_page_and_bad_frames(self):
        t = sample(walls=[line('s')])
        with self.assertRaises(ValueError):
            score(t, pageNumber=2)
        with self.assertRaises(ValueError):
            score(dict(t, transform=[2,0,0,1,0,0]))
        with self.assertRaises(ValueError):
            score(dict(t, crop=[0,0,99,12]))
        with self.assertRaises(ValueError):
            score(dict(t, unitStatus='known', unitsToMillimeters=0))

    def test_thickness_lane_and_angle(self):
        t = sample(walls=[line('s')])
        for mark in [line('A', y=11.501), line('A', t=5.01), dict(line('A'),end=[100,16])]:
            self.assertEqual(score(t,[mark])['walls']['ready']['covered'], 0)
        self.assertEqual(score(t,[line('A', t=5,y=11.5)])['walls']['ready']['passed'],1)
        self.assertEqual(score(t,[line('A', x1=80)])['walls']['ready']['passed'],1)

    def test_mirror_rotation_and_face_pair(self):
        faces = [[[0,8],[100,8]],[[100,12],[0,12]]]
        t = dict(sample(walls=[dict(id='A',faces=faces)]), transform=[0,-2,-2,0,20,200])
        found = dict(id='obs',start=[0,0],end=[0,200],thickness=8)
        self.assertTrue(score(t,[found])['passed'])

    def test_withheld_uses_ids(self):
        t = sample(walls=[line('s')])
        row = score(t,[line('B',y=60)],detected=[line('A')],
                    packet=dict(placementDecisions=[dict(wallId='A',reason='isolated')]))
        self.assertEqual([row['walls'][k]['passed'] for k in ('detected','withheld','ready')], [1,1,0])
        self.assertEqual(row['failures'][0]['earliest'],'withheld')
        self.assertEqual(row['failures'][0]['withheldReasons'],{'A':'isolated'})
        self.assertIn('no_placement', row['failures'][0]['later'])


class Openings(unittest.TestCase):
    def setUp(self):
        self.aperture = dict(id='D',start=[40,10],end=[60,10],kind='Door',host='s')
        self.source = sample(walls=[dict(line('s'), cuts=[[[40,10],[60,10]]])],
                             openings=[self.aperture], clear=[dict(id='c',polygon=box(45,8,10,4))])
        self.spans = [line('A',0,40),line('B',60,100)]
        self.door = dict(id='o',start=[60,10],end=[40,10],kind='Door',placementHostWallIds=['A','B'])
        self.graph = dict(nodes=[dict(id=i,position=[x,10]) for i,x in enumerate((0,40,60,100))],
                          edges=[dict(startNodeId=i,endNodeId=i+1,contributesWallMaterial=i!=1,
                                      openingIds=['o'] if i==1 else []) for i in range(3)])

    def test_located_hosted_connected_and_clear_are_separate(self):
        result = score(self.source,self.spans,openings=[self.door],wallGraph=self.graph)
        self.assertTrue(result['passed'])
        summary = result['doors']
        self.assertEqual([summary[k] for k in ('matched','hostCorrect','connected','clear')],[1]*4)
        self.graph['edges'][1]['contributesWallMaterial'] = True
        self.door['placementHostWallIds'] = ['A']
        result = score(self.source,self.spans, openings=[self.door], wallGraph=self.graph)
        self.assertFalse(result['passed'])
        self.assertEqual(result['openings']['disconnected'],1)
        self.assertEqual(result['openings']['hostErrors'],1)
        self.assertEqual(result['openings']['clear'],1)

    def test_swapped_door_window_and_wrong_jamb(self):
        result = score(self.source,self.spans,openings=[dict(self.door,kind='Window')])
        self.assertFalse(result['passed'])
        self.assertEqual((result['openings']['wrongType'],result['doors']['matched'],
                          result['windows']['unmatched']), (1,0,1))
        self.assertEqual(score(self.source,self.spans,openings=[dict(self.door,end=[37,10])])
                         ['openings']['located'],0)

    def test_material_overlap_in_cut_and_clear_probe(self):
        extra = dict(id='sliver',geometry=dict(kind='polygon',points=box(44,0,4,24)))
        packet = dict(pageNumber=1,materials=[extra])
        row = score(self.source,self.spans,openings=[self.door],material=packet)
        self.assertFalse(row['passed'])
        self.assertEqual((row['openings']['blocked'],row['clear']['blocked']), (1,1))
        self.assertEqual(row['falseMaterial']['area'],16)
        self.assertEqual(row['falseMaterial']['blockedCuts'],1)

    def test_duplicate_opening_and_typed_one_to_one(self):
        result = score(self.source,self.spans,openings=[self.door,dict(self.door,id='o2')])
        self.assertFalse(result['passed'])
        self.assertEqual(result['doors']['precision'],.5)
        self.assertEqual(result['doors']['duplicates'],1)


class Rooms(unittest.TestCase):
    def check(self, refs, actual):
        return score(sample(rooms=[dict(id=str(i),polygon=r) for i,r in enumerate(refs)]),
                     placementRoomReconstruction=dict(rooms=[dict(id=str(i),polygon=r)
                                                             for i,r in enumerate(actual)]))

    def test_shifted_polygon(self):
        row = self.check([box()],[box(5)])
        self.assertFalse(row['passed'])
        self.assertEqual(row['rooms']['boundaryErrors'],1)
        source = row['rooms']['items']['0']
        self.assertAlmostEqual(source['iou'],95/105)
        self.assertAlmostEqual(source['boundaryError'],5,places=5)

    def test_split_and_merge(self):
        halves = [box(w=50),box(x=50,w=50)]
        merged = self.check(halves,[box()])
        self.assertFalse(merged['passed'])
        self.assertEqual((merged['rooms']['merges'],merged['rooms']['matched']),(1,0))
        self.assertEqual(self.check([box()],halves)['rooms']['splits'],1)

    def test_missing_hole_and_concavity(self):
        t = sample(rooms=[dict(id='r',polygon=box(),holes=[box(20,20,10,10)])])
        row = score(t,placementRoomReconstruction=dict(rooms=[dict(id='p',polygon=box())]))
        self.assertEqual(row['rooms']['holeErrors'],1)
        self.assertEqual(row['rooms']['items']['r']['iou'],.99)
        l_shape = [(0,0),(8,0),(8,2),(2,2),(2,8),(0,8)]
        row = self.check([l_shape],[list(reversed(l_shape))])
        self.assertTrue(row['passed'])
        self.assertEqual(row['rooms']['items']['0']['observedArea'],28)

    def test_incidence_and_exterior(self):
        entry = dict(id='o',kind='Door',start=[20,0],end=[40,0])
        t = sample(rooms=[dict(id='r',polygon=box())],
                   openings=[dict(entry,incidentRooms=['r'],exterior=True)], exteriors=[dict(id='x',polygon=box())])
        actual = dict(rooms=[dict(id='placed',polygon=box())],
                      doorConnections=[dict(openingId='o',roomIds=['placed'],sides=[dict(kind='Exterior')])])
        kw = dict(placementRoomReconstruction=actual,openings=[entry],
                  placementExteriorReconstruction=dict(boundaryCandidates=[dict(id='e',polygon=box(),closed=True)]))
        self.assertTrue(score(t,**kw)['passed'])
        actual['doorConnections'][0]['sides'] = [dict(kind='Unresolved')]
        self.assertEqual(score(t,**kw)['rooms']['adjacencyErrors'],1)


class Reports(unittest.TestCase):
    def test_documented_source_example(self):
        data = json.loads(Path(__file__).with_name('geometry_example.json').read_bytes())
        result = score(data,[line('A',22,178,110,20)])
        self.assertTrue(result['passed'])
        self.assertEqual(result['walls']['ready']['covered'],156)
        self.assertEqual(result['clear']['blocked'],0)

    def test_order_stability_and_optimal_assignment(self):
        # First reference is eligible for both predictions. The second has only one candidate.
        p = dict(id='a',start=[0,0],end=[10,0],kind='Door')
        q = dict(p,id='b',start=[3,0],end=[13,0])
        t = sample(openings=[p,q])
        left = dict(p,id='first',start=[1,0],end=[11,0])
        right = dict(p,id='second',start=[-2,0],end=[8,0])
        a = score(t,openings=[left,right])
        b = score(dict(t,openings=[q,p]),openings=[right,left])
        self.assertEqual(a,b)
        self.assertEqual(a['openings']['matched'],2)
        self.assertIsNone(a['openings']['items'][0]['clear'])

    def test_routes_macro_missing_and_duplicate_page(self):
        a = score(dict(sample(walls=[line('s')]),route='mixed'),[line('A')])
        b = score(dict(sample(walls=[line('s',x1=200)]),sourceId='b',route='dxf'))
        result = summarize([b,a])
        self.assertEqual(result['counts']['ready']['fraction'],1/3)
        self.assertEqual(result['macroByPlan']['ready']['fraction'],.5)
        self.assertEqual(result['missing']['rooms'],2)
        self.assertIsNone(result['routes']['mixed']['counts']['rooms']['precision'])
        with self.assertRaises(ValueError):
            summarize([a,a])

    def test_pinned_cli_wrong_source_hash_and_no_overwrite(self):
        with TemporaryDirectory() as folder, redirect_stderr(io.StringIO()):
            path = Path(folder)
            row = dict(sha256={})
            def write(key, value):
                data = json.dumps(value).encode()
                row[key] = key+'.json'
                (path/row[key]).write_bytes(data)
                row['sha256'][key] = sha256(data).hexdigest()
            write('truth',sample(walls=[line('s')]))
            write('scan',dict(pages=[dict(pageNumber=1,walls=[])],sourceSha256='a'*64))
            write('placement',dict(pages=[dict(pageNumber=1,barriers=[],openings=[])]))
            src, dest = path/'test.json', path/'report.json'
            src.write_text(json.dumps(dict(schema=VERSION,cases=[row])))
            self.assertEqual(main([str(src),str(dest),'--strict']),1)
            old = dest.read_bytes()
            self.assertEqual(main([str(src),str(dest)]),2)
            self.assertEqual(dest.read_bytes(),old)
            (path/row['truth']).write_bytes(b'{}')
            self.assertEqual(main([str(src),str(path/'changed')]),2)
            write('truth',dict(sample(walls=[]),sourceSha256='b'*64))
            src.write_text(json.dumps(dict(schema=VERSION,cases=[row])))
            self.assertEqual(main([str(src),str(path/'wrong')]),2)


if __name__ == '__main__':
    unittest.main()
