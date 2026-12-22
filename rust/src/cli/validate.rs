pub(crate) mod batch;
pub(crate) mod crops;
#[cfg(feature = "published-contracts")]
mod published_scan;
mod spatial;
mod unique;
use openplantrace_rs::{export, model::Scan};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
};

const LIMIT: u64 = 512 * 1024 * 1024;
fn reader(path: &Path) -> Result<BufReader<std::io::Take<Box<dyn Read>>>, String> {
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > LIMIT {
        return Err("input exceeds 512 MiB".into());
    }
    let source: Box<dyn Read> = if path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("gz"))
    {
        Box::new(flate2::read::MultiGzDecoder::new(f))
    } else {
        Box::new(f)
    };
    let mut reader = BufReader::new(source.take(LIMIT + 1));
    if reader
        .fill_buf()
        .map_err(|e| e.to_string())?
        .starts_with(&[0xEF, 0xBB, 0xBF])
    {
        reader.consume(3);
    }
    Ok(reader)
}

pub(super) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let mut r = reader(path)?;
    let object = serde_json::from_reader(&mut r).map_err(|e| e.to_string())?;
    if r.get_ref().limit() == 0 {
        return Err("decompressed input exceeds 512 MiB".into());
    }
    Ok(object)
}

pub(super) fn read_value(path: &Path) -> Result<Value, String> {
    Ok(read_json::<unique::Unique>(path)?.0)
}

/// Additional independent checks against the drawing supplied by the caller.
/// Digest equality binds bytes. Only a rescan can verify their interpretation.
#[derive(Default)]
struct Drawing<'a> {
    file: Option<&'a Path>,
    page: Option<u32>,
}

impl Drawing<'_> {
    fn requested(&self) -> bool {
        self.file.is_some() || self.page.is_some()
    }

    fn verify(&self, scan: &Scan) -> Result<(), String> {
        if let Some(page) = self.page
            && !matches!(scan.pages.as_slice(), [p] if p.page_number == page)
        {
            return Err(format!("expected a single scan of original page {page}"));
        }
        if let Some(path) = self.file {
            use sha2::{Digest, Sha256};
            let expected = scan
                .source_sha256
                .as_deref()
                .ok_or("scan has no source digest; rescan the original before binding it")?;
            let file = fs::File::open(path).map_err(|e| format!("opening --source-file: {e}"))?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || meta.len() > LIMIT {
                return Err("--source-file must be a regular file up to 512 MiB".into());
            }
            let mut input = file.take(LIMIT + 1);
            let mut hash = Sha256::new();
            let mut buf = [0; 16 * 1024];
            loop {
                let n = input
                    .read(&mut buf)
                    .map_err(|e| format!("reading --source-file: {e}"))?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            let actual = hash
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            if LIMIT + 1 - input.limit() != meta.len() || !actual.eq_ignore_ascii_case(expected) {
                return Err("original drawing bytes do not match scan source SHA-256".into());
            }
        }
        Ok(())
    }
}

pub fn expand(args: Vec<String>) -> Result<(), String> {
    let (mut input, mut output) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("expand-compact SCAN.json[.gz] [--json NEW_FILE]");
                return Ok(());
            }
            "--json" if output.is_none() => {
                output = Some(Path::new(args.next().ok_or("missing output path")?))
            }
            _ if !arg.starts_with('-') && input.is_none() => input = Some(Path::new(arg)),
            _ => return Err(format!("unexpected compact scan argument: {arg}")),
        }
    }
    let value = read_value(input.ok_or("supply a compact scan")?)?;
    let expanded = openplantrace_rs::compact::decode(&value)?;
    if let Some(path) = output {
        super::batch::write_report(
            path,
            &serde_json::to_vec(&expanded).map_err(|e| e.to_string())?,
        )
    } else {
        super::print_json(&expanded, true)
    }
}

#[cfg(feature = "published-contracts")]
fn contract(bytes: &[u8]) -> Result<jsonschema::Validator, String> {
    let schema: Value =
        serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
            .map_err(|e| e.to_string())?;
    jsonschema::validator_for(&schema).map_err(|e| format!("invalid built-in schema: {e}"))
}

#[cfg(feature = "published-contracts")]
type Validators = std::collections::HashMap<String, jsonschema::Validator>;
#[cfg(not(feature = "published-contracts"))]
type Validators = ();
#[cfg(feature = "published-contracts")]
fn reference(
    value: &Value,
    kind: &str,
    deep: bool,
    validators: &mut Validators,
) -> Result<(), String> {
    let version = value["schemaVersion"]
        .as_str()
        .ok_or("missing schemaVersion")?;
    let bytes = super::schema::versioned(version)
        .ok_or_else(|| format!("unsupported schemaVersion: {version}"))?;
    if kind != "auto" {
        let named = super::schema::canonical_version(kind);
        if super::schema::versioned(&named).is_none() {
            return Err(format!("unknown artifact kind: {kind}"));
        }
        if version.rsplit_once(".v").map(|(family, _)| family)
            != named.rsplit_once(".v").map(|(family, _)| family)
        {
            return Err(format!("kind {kind} does not match {version}"));
        }
    }
    let compiled = match validators.entry(version.to_owned()) {
        std::collections::hash_map::Entry::Occupied(v) => v.into_mut(),
        std::collections::hash_map::Entry::Vacant(v) => v.insert(contract(bytes)?),
    };
    if let Err(e) = compiled.validate(value) {
        return Err(format!("{}: {e}", e.instance_path()));
    }
    if version == "openplantrace.wall-truth.v1" {
        super::wall_truth::validate(value)?;
    } else if deep && version == "openplantrace.scan.v72" {
        published_scan::verify(value)?;
    } else if deep {
        return Err(format!(
            "deep semantic validation is unavailable for {version}"
        ));
    }
    Ok(())
}

#[cfg(not(feature = "published-contracts"))]
fn reference(_: &Value, _: &str, _: bool, _: &mut Validators) -> Result<(), String> {
    Err("this build omits published-contract validation".into())
}

pub(super) fn check_reference_value(value: &Value, kind: &str) -> Result<(), String> {
    reference(value, kind, false, &mut Validators::default())
}

/// Keep the common path streaming, including gzip. Compact archives must
/// decode to a native scan before they can stand in for that scan.
fn native_source(path: &Path) -> Result<Scan, String> {
    match read_json::<Scan>(path) {
        Ok(scan) => Ok(scan),
        Err(original) => {
            let value = read_value(path)?;
            if value["schemaVersion"] != openplantrace_rs::compact::NATIVE {
                return Err(original);
            }
            let expanded = openplantrace_rs::compact::decode(&value)?;
            drop(value);
            serde_json::from_value(expanded).map_err(|e| e.to_string())
        }
    }
}

/// A source document hash alone cannot distinguish page selections,
/// calibrations or differing evidence extracted from the same drawing.
/// Hash the validated, normalized native data in serialization order,
/// releasing the first scan before opening the second.
fn check_scan(scan: Scan, source: Option<&Path>, drawing: &Drawing<'_>) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    struct DigestWriter(Sha256);
    impl std::io::Write for DigestWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn fingerprint(scan: Scan) -> Result<[u8; 32], String> {
        let mut sink = DigestWriter(Sha256::new());
        serde_json::to_writer(&mut sink, &scan).map_err(|e| e.to_string())?;
        Ok(sink.0.finalize().into())
    }
    drawing.verify(&scan)?;
    export::validate(&scan)?;
    if let Some(path) = source {
        let actual = fingerprint(scan)?;
        let original =
            native_source(path).map_err(|e| format!("cannot read --source-scan: {e}"))?;
        export::validate(&original).map_err(|e| format!("invalid --source-scan: {e}"))?;
        if actual != fingerprint(original)? {
            return Err("native scan differs from --source-scan".into());
        }
    }
    Ok(())
}

fn check(
    path: &Path,
    kind: &str,
    deep: bool,
    source_scan: Option<&Path>,
    batch_root: Option<&Path>,
    drawing: &Drawing<'_>,
) -> Result<String, String> {
    let binding = source_scan.is_some() || drawing.requested();
    if batch_root.is_some() {
        if !deep
            || binding
            || !matches!(
                kind,
                "auto" | "batch-result" | "batch-summary" | "batch-run"
            )
        {
            return Err("--batch-root requires deep batch validation".into());
        }
        let v = read_value(path)?;
        if v["schemaVersion"] != "openplantrace.rust.batch.v1" {
            return Err("--batch-root requires a native batch report".into());
        }
        // Only follow a bundle location supplied explicitly by the caller.
        // An external report can declare any outputDirectory in its JSON.
        batch::verify(&v, batch_root)?;
        return Ok("openplantrace.rust.batch.v1".into());
    }
    // The common native path stays streaming and retains all domain validation.
    if (source_scan.is_none() && matches!(kind, "auto" | "scan")) || kind == "native-scan" {
        if let Ok(scan) = read_json::<Scan>(path) {
            if scan.schema_version.starts_with("openplantrace.rust.scan.") {
                let schema = scan.schema_version.clone();
                check_scan(scan, source_scan, drawing)?;
                return Ok(schema);
            }
        }
        if kind == "native-scan" {
            return Err("invalid native scan".into());
        }
    }
    let mut validators = Validators::default();
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
    {
        if binding {
            return Err("source binding cannot validate a crop manifest".into());
        }
        if !matches!(kind, "auto" | "kvemo-crops") {
            return Err("JSON Lines requires kvemo-crops kind".into());
        }
        let mut lines = reader(path)?;
        let mut line = String::new();
        let mut count = 0usize;
        loop {
            line.clear();
            if lines.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            count += 1;
            let unique::Unique(v) =
                serde_json::from_str(&line).map_err(|e| format!("entry {count}: {e}"))?;
            (if v["schemaVersion"] == openplantrace_rs::visual::dataset::SCHEMA {
                crops::verify(
                    &v,
                    deep.then_some(
                        path.parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or(Path::new(".")),
                    ),
                )
            } else {
                reference(&v, "kvemo-crops", deep, &mut validators)
            })
            .map_err(|e| format!("entry {count}: {e}"))?;
        }
        if lines.get_ref().limit() == 0 {
            return Err("decompressed input exceeds 512 MiB".into());
        }
        if count == 0 {
            return Err("empty crop manifest".into());
        }
        return Ok(format!("{count} crop entries"));
    }
    let v = read_value(path)?;
    let schema = v["schemaVersion"].as_str().unwrap_or("");
    if source_scan.is_some()
        && matches!(kind, "auto" | "scan")
        && openplantrace_rs::model::native_scan_revision(schema).is_some()
    {
        let scan: Scan = serde_json::from_value(v).map_err(|e| e.to_string())?;
        let schema = scan.schema_version.clone();
        check_scan(scan, source_scan, drawing)?;
        return Ok(schema);
    }
    if schema == "openplantrace.rust.batch.v1" {
        if binding {
            return Err("use --deep --batch-root for batch validation".into());
        }
        if !matches!(
            kind,
            "auto" | "batch-result" | "batch-summary" | "batch-run"
        ) {
            return Err(format!("kind {kind} does not match {schema}"));
        }
        batch::verify(
            &v,
            deep.then_some(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            ),
        )?;
        return Ok(schema.to_owned());
    }
    if matches!(
        schema,
        openplantrace_rs::compact::NATIVE | openplantrace_rs::compact::REFERENCE
    ) {
        if !matches!(kind, "auto" | "scan-compact" | "compact-scan") {
            return Err(format!("kind {kind} does not match {schema}"));
        }
        let expanded = openplantrace_rs::compact::decode(&v)?;
        if schema == openplantrace_rs::compact::REFERENCE {
            if binding {
                return Err(
                    "source binding requires a native scan, compact scan or projection".into(),
                );
            }
            reference(&v, "scan-compact", false, &mut validators)?;
            reference(&expanded, "scan", deep, &mut validators)?;
        } else {
            let scan: Scan = serde_json::from_value(expanded).map_err(|e| e.to_string())?;
            check_scan(scan, source_scan, drawing)?;
        }
        return Ok(schema.to_owned());
    }
    if kind == "geojson" || (kind == "auto" && v["type"] == "FeatureCollection") {
        if binding {
            return Err("source binding cannot certify a GeoJSON transform".into());
        }
        return spatial::verify(&v);
    }
    let projection = match schema {
        "openplantrace.rust.structure.v1" | "openplantrace.rust.structure.v2" => Some("structure"),
        "openplantrace.rust.placement.v1"
        | "openplantrace.rust.placement.v2"
        | "openplantrace.rust.placement.v3" => Some("placement"),
        "openplantrace.rust.local-features.v1" => Some("local-features"),
        "openplantrace.rust.connections.v1" => Some("connections"),
        export::integration::SCHEMA => Some("integration"),
        "openplantrace.rust.material-view.v1" => Some("material-view"),
        _ => None,
    };
    if let Some(which) = projection {
        if kind != "auto" && kind != which && !(which == "material-view" && kind == "material") {
            return Err(format!("kind {kind} does not match {schema}"));
        }
        let parent = path.parent().unwrap_or(Path::new("."));
        let raw = parent.join("scan.json");
        let source = if raw.is_file() {
            raw
        } else {
            parent.join("scan.json.gz")
        };
        let scan = native_source(source_scan.unwrap_or(&source)).map_err(|e| {
            format!("native projection validation requires the bundle's source scan: {e}")
        })?;
        drawing.verify(&scan)?;
        export::validate(&scan)?;
        let mut expected = match which {
            "structure" => export::structure(&scan),
            "integration" => export::integration::project(&scan)?,
            "placement" => export::placement(&scan),
            "connections" => export::connections(&scan),
            "material-view" => serde_json::to_value(export::material_view::project(&scan)?)
                .map_err(|error| error.to_string())?,
            _ => export::spatial(&scan, None)?,
        };
        // The first two releases omitted the optional page extents from their structure export.
        if which == "structure"
            && matches!(
                scan.engine_version.as_str(),
                "0.12.24-alpha.1" | "0.12.25-alpha.2"
            )
        {
            if let (Some(stored), Some(pages)) =
                (v["pages"].as_array(), expected["pages"].as_array_mut())
            {
                for (old, page) in stored.iter().zip(pages) {
                    if old.get("width").is_none() && old.get("height").is_none() {
                        if let Some(obj) = page.as_object_mut() {
                            obj.remove("width");
                            obj.remove("height");
                        }
                    }
                }
            }
        }
        if expected != v {
            return Err(format!("{which} differs from the source scan"));
        }
        return Ok(schema.to_owned());
    }
    if binding {
        return Err("source binding requires a native scan, compact scan or projection".into());
    }
    reference(&v, kind, deep, &mut validators)?;
    Ok(v["schemaVersion"].as_str().unwrap_or("").to_owned())
}

pub fn run(args: Vec<String>) -> Result<(), String> {
    let (mut input, mut kind, mut output, mut deep, mut compact) =
        (None, "auto", None, false, false);
    let mut args = args.iter();
    let mut source_scan = None;
    let mut batch_root = None;
    let mut drawing = Drawing::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--kind" => kind = args.next().ok_or("missing artifact kind")?,
            "--deep" => deep = true,
            "--batch-root" if batch_root.is_none() => {
                batch_root = Some(Path::new(
                    args.next().ok_or("missing batch root directory")?,
                ))
            }
            "--source-scan" if source_scan.is_none() => {
                source_scan = Some(Path::new(args.next().ok_or("missing source scan path")?))
            }
            "--source-file" if drawing.file.is_none() => {
                drawing.file = Some(Path::new(args.next().ok_or("missing original drawing")?))
            }
            "--source-page" if drawing.page.is_none() => {
                drawing.page = Some(
                    args.next()
                        .and_then(|v| v.parse::<u32>().ok())
                        .filter(|&n| n > 0)
                        .ok_or("supply a positive --source-page")?,
                );
            }
            "--compact-json" => compact = true,
            "--json" if output.is_none() => {
                output = Some(Path::new(args.next().ok_or("missing report path")?))
            }
            "-h" | "--help" => {
                println!(
                    "validate ARTIFACT [--kind KIND] [--source-scan SCAN.json] [--source-file ORIGINAL] [--source-page N] [--deep [--batch-root DIRECTORY]] [--json REPORT] [--compact-json]\n--source-file checks the source digest. --source-page requires a single original page. Neither option rescans the drawing."
                );
                return Ok(());
            }
            _ if input.is_none() && !arg.starts_with('-') => input = Some(Path::new(arg)),
            _ => return Err(format!("unexpected validation argument: {arg}")),
        }
    }
    let input = input.ok_or("supply an artifact to validate")?;
    if let Some(dest) = output {
        super::outputs::check_report_target(
            dest,
            [
                Some(input),
                source_scan,
                drawing.file,
                batch_root.filter(|p| !p.is_dir()),
            ]
            .into_iter()
            .flatten(),
        )?;
    }
    let result = check(input, kind, deep, source_scan, batch_root, &drawing);
    if let Some(output) = output {
        // A failed projection lookup can also refer to an implicit companion.
        // Never leave a failure report in place of a missing bundle scan.
        if result.is_err() && source_scan.is_none() {
            let raw = input.with_file_name("scan.json");
            let compressed = input.with_file_name("scan.json.gz");
            super::outputs::check_report_target(output, [raw.as_path(), compressed.as_path()])?;
        }
        let report = json!({"schemaVersion":"openplantrace.rust.validation.v1","path":input,"valid":result.is_ok(),"artifactVersion":result.as_ref().ok(),"error":result.as_ref().err()});
        let bytes = if compact {
            serde_json::to_vec(&report)
        } else {
            serde_json::to_vec_pretty(&report)
        }
        .map_err(|e| e.to_string())?;
        super::batch::write_report(output, &bytes)?;
    }
    let version = result?;
    println!("Valid: {version}");
    Ok(())
}
