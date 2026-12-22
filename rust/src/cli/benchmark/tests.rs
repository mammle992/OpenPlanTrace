use super::*;

// Source-contract fixtures only. They deliberately avoid running detection so
// these tests distinguish original source provenance from observed wall counts.
fn source_page(
    route: Option<PdfRoute>,
    native_line: bool,
    recovered_line: bool,
) -> openplantrace_rs::model::PageScan {
    let mut primitives = Vec::new();
    if route.is_some_and(|r| r != PdfRoute::Vector) || recovered_line {
        primitives.push(json!({"id":"image", "shape":{
            "kind":"image", "min":{"x":0.,"y":0.}, "max":{"x":100.,"y":100.}
        }}));
    }
    for (present, id, y) in [
        (native_line, "authored-line", 10.),
        (recovered_line, "measured-face", 20.),
    ] {
        if present {
            primitives.push(json!({"id":id, "shape":{
                "kind":"line", "start":{"x":0.,"y":y}, "end":{"x":100.,"y":y}
            }}));
        }
    }
    let input = route.map(|route| {
        let raster = route != PdfRoute::Vector;
        json!({
            "route":route, "vectorPrimitiveCount":usize::from(native_line),
            "sourceImageIds":if raster {vec!["image"]} else {vec![]},
            "imageCoverage":if raster {1.} else {0.},
            "renderWidth":if raster {100} else {0},
            "renderHeight":if raster {100} else {0},
            "threshold":if raster {174} else {0},
            // The source id is intentionally not named raster:*. Recorded
            // provenance, rather than a spelling heuristic, identifies it.
            "rasterSourceIds":if recovered_line {vec!["measured-face"]} else {vec![]},
            "bands":[]
        })
    });
    serde_json::from_value(json!({
        "pageNumber":1, "width":100., "height":100., "pdfInput":input,
        "calibrationSourceIds":[], "primitives":primitives, "walls":[],
        "openings":[], "nodes":[], "edges":[], "rooms":[], "objects":[],
        "objectGroups":[], "roomConnections":[], "drawingFeatures":[],
        "semantics":openplantrace_rs::semantics::PageSemantics::default(),
        "roomAnnotations":[], "warnings":[]
    }))
    .unwrap()
}

fn source_inventory(mut pages: Vec<openplantrace_rs::model::PageScan>) -> Inventory {
    for (i, page) in pages.iter_mut().enumerate() {
        page.page_number = i as u32 + 1;
    }
    Inventory::new(&openplantrace_rs::model::Scan {
        source_sha256: None,
        visual_classification: None,
        schema_version: openplantrace_rs::model::CURRENT_NATIVE_SCAN.into(),
        engine_version: "source-contract-test".into(),
        layer_profile: None,
        object_label_profile: None,
        pages,
        warnings: vec![],
    })
}

fn source_assertions(expect: Value, inventory: &Inventory, name: &str) -> Vec<Value> {
    evaluate(&expect, inventory, Path::new(name), 0.).unwrap().0
}

#[test]
fn source_provenance_preserves_vector_pdf_and_dxf_contracts() {
    for (route, name, ingestion, geometry, loader) in [
        (
            Some(PdfRoute::Vector),
            "plan.pdf",
            "pdf-vector",
            "pdf-vector-geometry",
            "lopdf",
        ),
        (
            None,
            "plan.dxf",
            "dxf-vector",
            "dxf-vector-geometry",
            "OpenPlanTrace Rust ASCII DXF",
        ),
    ] {
        let inventory = source_inventory(vec![source_page(route, true, false)]);
        let checks = source_assertions(
            json!({
                "requiredSourceIngestionPath":ingestion,
                "requiredSourceGeometryBasis":geometry,
                "requiredSourceLoader":loader,
                "requiredSourceReadinessStatus":"VectorGeometryReady",
                "requireSourceVectorGeometryReady":true,
                "requireRasterDerivedSource":false,
                "requireSourceOcr":false
            }),
            &inventory,
            name,
        );
        assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
    }
}

#[test]
fn source_provenance_raster_faces_do_not_become_native_vectors() {
    let inventory = source_inventory(vec![source_page(Some(PdfRoute::Raster), false, true)]);
    let checks = source_assertions(
        json!({
            "requiredSourceIngestionPath":"pdf-raster",
            "requiredSourceGeometryBasis":"pdf-raster-derived-geometry",
            "requiredSourceReadinessStatus":"RasterGeometryObserved",
            "requireSourceVectorGeometryReady":false,
            "requireRasterDerivedSource":true,
            "forbiddenSourceEvidenceContains":["ingestionPath=pdf-vector"]
        }),
        &inventory,
        "scan.pdf",
    );
    assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
    // Raster presence alone cannot decide whether the drawing requires OCR.
    for expected in [false, true] {
        let checks =
            source_assertions(json!({"requireSourceOcr":expected}), &inventory, "scan.pdf");
        assert_eq!(checks[1]["passed"], false);
        assert_eq!(checks[1]["status"], "Unsupported");
        assert!(checks[1]["actual"].is_null());
    }
}

#[test]
fn source_provenance_empty_raster_does_not_claim_recovered_geometry() {
    let inventory = source_inventory(vec![source_page(Some(PdfRoute::Raster), false, false)]);
    let checks = source_assertions(
        json!({
            "requiredSourceIngestionPath":"pdf-raster",
            "requiredSourceGeometryBasis":"pdf-raster-images",
            "requiredSourceReadinessStatus":"RasterImageOnly",
            "requireSourceVectorGeometryReady":false,
            "requireRasterDerivedSource":true
        }),
        &inventory,
        "scan.pdf",
    );
    assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
}

#[test]
fn source_provenance_mixed_page_and_separate_vector_raster_pages_agree() {
    for pages in [
        vec![source_page(Some(PdfRoute::Mixed), true, true)],
        vec![
            source_page(Some(PdfRoute::Vector), true, false),
            source_page(Some(PdfRoute::Raster), false, true),
        ],
        vec![
            source_page(Some(PdfRoute::Raster), false, true),
            source_page(Some(PdfRoute::Vector), true, false),
        ],
    ] {
        let checks = source_assertions(
            json!({
                "requiredSourceIngestionPath":"pdf-mixed",
                "requiredSourceGeometryBasis":"mixed-pdf-vector-and-raster",
                "requiredSourceReadinessStatus":"MixedGeometryObserved",
                "requireSourceVectorGeometryReady":true,
                "requireRasterDerivedSource":true
            }),
            &source_inventory(pages),
            "mixed.pdf",
        );
        assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
    }
}

#[test]
fn source_provenance_missing_pdf_metadata_remains_unknown() {
    for pages in [
        vec![source_page(None, true, false)],
        vec![source_page(None, false, true)],
        vec![
            source_page(Some(PdfRoute::Vector), true, false),
            source_page(None, false, true),
        ],
    ] {
        let inventory = source_inventory(pages);
        let checks = source_assertions(
            json!({
                "requiredSourceIngestionPath":"pdf-unknown",
                "requiredSourceGeometryBasis":"unknown-pdf-geometry",
                "requiredSourceReadinessStatus":"Unknown"
            }),
            &inventory,
            "archive.pdf",
        );
        assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
        for name in [
            "requireSourceVectorGeometryReady",
            "requireRasterDerivedSource",
            "requireSourceOcr",
        ] {
            for expected in [false, true] {
                let checks = source_assertions(json!({name:expected}), &inventory, "archive.pdf");
                assert_eq!(checks[1]["passed"], false);
                assert_eq!(checks[1]["status"], "Unsupported");
                assert!(checks[1]["actual"].is_null());
            }
        }
    }
}

#[test]
fn one_to_one_target_matching_and_unknown_fields_fail_closed() {
    let rows =
        vec![json!({"id":"d","pageNumber":1,"openingType":"Door","openingOperation":"Hinged"})];
    let mut checks = Vec::new();
    let door = json!({"openingType":"Door","openingOperation":"Hinged"});
    let r = targets::evaluate(
        "openings",
        &json!({"targets":[door.clone(),door]}),
        &rows,
        &mut checks,
    )
    .unwrap();
    assert_eq!(r["matchedCount"], 1);
    assert_eq!(r["recall"], 0.5);
    assert_eq!(checks[0]["passed"], false);
    assert!(
        targets::evaluate(
            "openings",
            &json!({"targets":[{"isSpaceStation":true}]}),
            &[],
            &mut checks
        )
        .is_err()
    );
}
#[test]
fn target_assignment_is_invariant_to_both_orderings_and_keeps_the_best_geometry() {
    let generic = json!({"id":"generic","pageNumber":1});
    let specific = json!({"id":"specific","pageNumber":1,"label":"North"});
    let north = json!({"id":"a","pageNumber":1,"label":"North"});
    let south = json!({"id":"b","pageNumber":1,"label":"South"});
    for targets in [[&generic, &specific], [&specific, &generic]] {
        for rows in [
            [north.clone(), south.clone()],
            [south.clone(), north.clone()],
        ] {
            let r = targets::evaluate("walls", &json!({"targets":targets}), &rows, &mut Vec::new())
                .unwrap();
            assert_eq!(r["matchedCount"], 2);
            for m in r["matches"].as_array().unwrap() {
                let id = if m["targetId"] == "generic" { "b" } else { "a" };
                assert_eq!(m["detectionId"], id);
            }
        }
    }
    let bounds = |x| json!({"x": x, "y": 0, "width": 10, "height": 10});
    let rows = [
        json!({"id":"a","bounds":bounds(0)}),
        json!({"id":"b","bounds":bounds(4)}),
    ];
    let spec =
        json!({"targets":[{"id":"first","bounds":bounds(1)},{"id":"second","bounds":bounds(0)}]});
    let r = targets::evaluate("walls", &spec, &rows, &mut Vec::new()).unwrap();
    assert_eq!(r["matches"][0]["detectionId"], "b");
    assert_eq!(r["matches"][1]["detectionId"], "a");
    let r = targets::evaluate("walls", &spec, &rows[..1], &mut Vec::new()).unwrap();
    assert_eq!(r["matches"][0]["matched"], false);
    assert_eq!(r["matches"][1]["score"], 1.);
}

#[test]
fn only_rerunning_the_same_failed_check_can_resolve_it() {
    let case = json!({"fixtureId":"plan","sourcePath":"plan.dxf","passed":false,"durationMilliseconds":12,"skipped":false,
        "assertions":[check("walls.min",json!(3),json!(2),false)],
        "metrics":[{"detector":"walls","expectedCount":1,"targetCriteria":[{"pageNumber":1}],"recall":0.}]});
    let base = json!({"schemaVersion":RESULT,"cases":[case],"scanSettings":{"maxWallSeeds":100}});
    let mut fixed = base.clone();
    fixed["cases"][0]["assertions"][0] = check("walls.min", json!(3), json!(3), true);
    fixed["cases"][0]["passed"] = json!(true);
    let options = Args::parse("benchmark-compare", vec![]).unwrap();
    let result = reports::compare(&base, &fixed, &options).unwrap();
    assert_eq!(result["regressionCount"], 0);
    assert_eq!(result["improvementCount"], 2);
    for (field, replacement) in [
        ("/cases/0/assertions", json!([])),
        ("/cases/0/assertions/0/expected", json!(2)),
        ("/cases/0/metrics", json!([])),
        ("/cases/0/metrics/0/targetCriteria/0/pageNumber", json!(2)),
        ("/cases/0/sourcePath", json!("other.dxf")),
        ("/cases/0/skipped", json!(true)),
        ("/scanSettings/maxWallSeeds", json!(5)),
    ] {
        let mut changed = fixed.clone();
        *changed.pointer_mut(field).unwrap() = replacement;
        let r = reports::compare(&base, &changed, &options).unwrap();
        assert_eq!(r["improvementCount"], 0, "{field}");
        assert!(r["regressionCount"].as_u64().unwrap() > 0, "{field}");
        assert!(
            !r["cases"][0]["unassessed"].as_array().unwrap().is_empty(),
            "{field}"
        );
    }
}

#[test]
fn measured_wall_target_handles_direction_and_offset() {
    let p = |x, y| json!({"x":x,"y":y});
    let line = json!({"start":p(0,0),"end":p(100,0)});
    let rows = vec![json!({"id":"w","centerLine":line})];
    let mut checks = Vec::new();
    let target = json!({"centerLine":{"start":p(100,1),"end":p(0,1)},"maxLineDistance":2.0});
    let r = targets::evaluate("walls", &json!({"targets":[target]}), &rows, &mut checks).unwrap();
    assert_eq!(r["matchedCount"], 1);
    let target = json!({"centerLine":{"start":p(100,9),"end":p(0,9)},"maxLineDistance":2.0});
    let r = targets::evaluate("walls", &json!({"targets":[target]}), &rows, &mut checks).unwrap();
    assert_eq!(r["matchedCount"], 0);
}
#[test]
fn golden_manifest_reports_legacy_only_gates_and_real_native_evidence() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/golden/benchmark.json");
    let r = benchmark(&root, &ScanSettings::default()).unwrap();
    assert_eq!(r["passed"], false);
    let case = &r["cases"][0];
    let categories: Vec<_> = case["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["name"] == "requiredLayerCategories")
        .collect();
    assert_eq!(categories.len(), 5);
    assert!(categories.iter().all(|c| c["passed"] == true));
    assert_eq!(case["scanSucceeded"], true);
    assert!(
        case["assertions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "requiredRegionKinds"
                && a["expected"] == "MainFloorPlan"
                && a["passed"] == true)
    );
    let ms = case["metrics"].as_array().unwrap();
    for key in ["rooms", "openings", "object_groups"] {
        let m = ms.iter().find(|m| m["detector"] == key).unwrap();
        assert_eq!(m["matchedCount"], 1);
    }
    assert!(
        case["assertions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "stageExpectations" && a["passed"] == false)
    );
}

#[test]
fn removing_a_previously_tested_fixture_is_a_regression() {
    let c = json!({"fixtureId":"kept","passed":true,"durationMilliseconds":0,"skipped":false,"assertions":[]});
    let a = json!({"schemaVersion":RESULT,"cases":[c]});
    let b = json!({"schemaVersion":RESULT,"cases":[]});
    let opts = Args::parse("benchmark-compare", vec![]).unwrap();
    let delta = reports::compare(&a, &b, &opts).unwrap();
    assert_eq!(delta["regressionCount"], 1);
    assert_eq!(delta["removed"], json!(["kept"]));
}

#[test]
fn serialized_csharp_drafts_keep_null_defaults_and_target_provenance_inactive() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/golden/semantic-smoke.dxf");
    let scan = pipeline::scan_file(&root, &Options::default(), None).unwrap();
    let native = Inventory::new(&scan);
    let spec = json!({"maxAnnotations":null,"stageExpectations":[],"requiredGridLabels":[],
        "roomMetrics":{"hasExpectations":true,"precisionScoringEnabled":false,"minPrecision":null,"targets":[
            {"id":"room","label":"OFFICE","openingType":null,"confidence":0.8,"sourcePrimitiveIds":["legacy-id"],"evidence":["reviewed"]}]}});
    let (checks, metrics) = evaluate(&spec, &native, &root, 0.).unwrap();
    assert!(checks.iter().all(|c| c["passed"] == true));
    assert_eq!(metrics[0]["matchedCount"], 1);
    let (checks, _) = evaluate(&json!({"inventedConstraint":null}), &native, &root, 0.).unwrap();
    assert!(checks.iter().any(|c| c["passed"] == false));
}

#[test]
fn benchmark_profiles_use_the_same_thresholds_and_source_objects_on_every_fixture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let example = root.join("docs/object-label-profile.example.json");
    let layers = root.join("docs/layer-profile.example.json");
    let args = [
        "--min-wall-length",
        "24",
        "--min-wall-fragment",
        "4",
        "--min-opening-gap",
        "8",
        "--max-opening-gap",
        "60",
        "--wall-snap",
        "2.5",
        "--max-wall-candidates",
        "3200",
        "--layer-category",
        "A-WALL=Text",
        "--layer-category",
        "A-WALL=Wall",
        "--layer-profile",
        layers.to_str().unwrap(),
        "--object-label-profile",
        example.to_str().unwrap(),
    ];
    let parsed = Args::parse("benchmark", args.iter().map(|s| s.to_string()).collect()).unwrap();
    assert_eq!(parsed.scan.thresholds.snap_tolerance, 2.5);
    assert_eq!(parsed.scan.thresholds.max_wall_seeds, 3200);
    let fixture = json!({"id":"scope","sourcePath":"semantic-smoke.dxf","expectations":{"maxWalls":0,
        "objectMetrics":{"targets":[{"objectCategory":"Equipment","text":"Isolation valve"},{"objectCategory":"Equipment","text":"Isolation valve"}]},
        "objectGroupMetrics":{"targets":[{"text":"Isolation valve","minCount":2,"requiresReview":false}]}}});
    let dir = root.join("samples/golden");
    for id in ["first", "repeat"] {
        let mut f = fixture.clone();
        f["id"] = id.into();
        let case = scan_case(&f, &dir, &parsed.scan).unwrap();
        assert_eq!(case["passed"], true, "{case}");
        assert_eq!(case["counts"]["walls"], 0);
        assert_eq!(case["counts"]["objects"], 3);
    }
    assert_eq!(
        scan_case(&fixture, &dir, &ScanSettings::default()).unwrap()["passed"],
        false
    );
    assert!(
        Args::parse(
            "benchmark-draft",
            vec![
                "--object-label-profile".into(),
                example.display().to_string()
            ]
        )
        .is_err()
    );
    assert!(
        Args::parse(
            "benchmark",
            vec!["--max-wall-candidates".into(), "2.5".into()]
        )
        .is_err()
    );
    assert!(
        Args::parse(
            "benchmark",
            vec![
                "--min-opening-gap".into(),
                "78".into(),
                "--max-opening-gap".into(),
                "30".into()
            ]
        )
        .is_err()
    );
}
