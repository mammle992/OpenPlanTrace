use openplantrace_rs::{
    export,
    model::{PageScan, Scan},
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

// Resolve existing parent aliases but allow a fresh nested destination.
// Keep the user's spelling for publication, fold case only for comparisons.
fn absolute(path: &Path) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut suffix = Vec::new();
    let mut current = absolute.as_path();
    loop {
        match current.canonicalize() {
            Ok(mut parent) => {
                if !suffix.is_empty() && !parent.is_dir() {
                    return Err(format!(
                        "output parent is not a directory: {}",
                        current.display()
                    ));
                }
                for part in suffix.into_iter().rev() {
                    parent.push(part);
                }
                return Ok(parent);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = current.file_name() else {
                    return Err(format!("invalid output path: {}", path.display()));
                };
                suffix.push(name);
                current = current.parent().ok_or("missing output parent")?;
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

fn key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
    }
}

// Check the spelling before Windows normalizes trailing dots/spaces, redirects
// DOS devices or treats a colon as an alternate stream of an existing file.
pub(crate) fn check_destination(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("missing output path".into());
    }
    #[cfg(windows)]
    for part in path.components() {
        let std::path::Component::Normal(name) = part else {
            continue;
        };
        let name = name.to_string_lossy();
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n));
        if name.ends_with([' ', '.']) || name.contains(':') || device {
            return Err(format!(
                "ambiguous or reserved Windows output name: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

// Validation can emit an error report even if an input does not exist. Do
// not create a file or directory at the missing source path on that failure.
pub(super) fn check_report_target<'a>(
    output: &Path,
    inputs: impl IntoIterator<Item = &'a Path>,
) -> Result<(), String> {
    preflight([output])?;
    let target = key(&absolute(output)?);
    for path in inputs {
        let input = key(&absolute(path)?);
        if target.starts_with(&input) || input.starts_with(&target) {
            return Err("output conflicts with an input path".into());
        }
    }
    Ok(())
}

pub(super) fn preflight<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<(), String> {
    let mut destinations = BTreeSet::new();
    for path in paths {
        check_destination(path)?;
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
            Ok(_) => return Err(format!("output already exists: {}", path.display())),
        }
        let normalized = key(&absolute(path)?);
        if normalized.file_name().is_none() || !destinations.insert(normalized) {
            return Err(format!(
                "output requested twice or invalid: {}",
                path.display()
            ));
        }
    }
    for dest in &destinations {
        if dest
            .ancestors()
            .skip(1)
            .any(|parent| destinations.contains(parent))
        {
            return Err(format!(
                "output is also a parent directory: {}",
                dest.display()
            ));
        }
    }
    Ok(())
}

pub fn write_profile(path: &Path) -> Result<(), String> {
    super::batch::write_report(path, &openplantrace_rs::stage_profile::snapshot()?)
        .map_err(|e| format!("stage profile: {e}"))
}

struct StagedFile(PathBuf);
impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stage_for(path: &Path) -> Result<(StagedFile, fs::File), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    loop {
        let tmp = parent.join(format!(
            ".openplantrace-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::File::create_new(&tmp) {
            Ok(file) => return Ok((StagedFile(tmp), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("staging {}: {e}", path.display())),
        }
    }
}

// Windows file servers and sandboxed volumes can prohibit hard links.
// MoveFileExW with zero flags moves a closed sibling without ever replacing
// an existing file. std::fs::rename permits replacement on Windows.
#[cfg(windows)]
fn publish_one(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    fn wide(path: &Path) -> std::io::Result<Vec<u16>> {
        let path = std::path::absolute(path)?;
        let mut data: Vec<u16> = path.as_os_str().encode_wide().collect();
        if data.contains(&0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "NUL in output path",
            ));
        }
        data.push(0);
        Ok(data)
    }
    let from = wide(source)?;
    let to = wide(destination)?;
    // SAFETY: Both UTF-16 buffers are NUL terminated and live throughout
    // this synchronous call. No overwrite or cross-volume copy is requested.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish_one(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::hard_link(source, destination)
}

// Stage all outputs before publishing any. Roll back our links on failure.
fn publish(staged: &[(StagedFile, PathBuf)]) -> Result<(), String> {
    for (i, (temp, path)) in staged.iter().enumerate() {
        if let Err(e) = publish_one(&temp.0, path) {
            for (_, linked) in &staged[..i] {
                let _ = fs::remove_file(linked);
            }
            return Err(format!(
                "publishing {} without replacing existing files: {e}",
                path.display()
            ));
        }
    }
    Ok(())
}

pub(super) fn write_reports(reports: &[(&Path, impl AsRef<[u8]>)]) -> Result<(), String> {
    preflight(reports.iter().map(|(path, _)| *path))?;
    let mut staged = Vec::new();
    for (path, bytes) in reports {
        let (temp, mut file) = stage_for(path)?;
        file.write_all(bytes.as_ref())
            .and_then(|_| file.flush())
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
        drop(file);
        staged.push((temp, path.to_path_buf()));
    }
    publish(&staged)
}

// Both paths have been resolved up to the first missing component. Compare
// folded Windows names, then recover the actual spelling of the suffix.
fn relative_to(root: &Path, path: &Path) -> Option<PathBuf> {
    key(path)
        .starts_with(key(root))
        .then(|| path.components().skip(root.components().count()).collect())
}

#[derive(Clone, Copy)]
enum Artifact {
    Scan,
    Placement,
    Integration,
    Structure,
    Connections,
    ConnectionsSvg,
    MaterialSvg,
    MaterialJson,
    Geographic,
    Local,
    Svg,
    Compact,
    CompactGzip,
}

impl Artifact {
    fn bundle_name(self) -> Option<&'static str> {
        match self {
            Self::Scan => Some("scan.json"),
            Self::Structure => Some("structure.json"),
            Self::Placement => Some("placement.json"),
            Self::Connections => Some("connections.json"),
            Self::Local => Some("plan.local.json"),
            Self::Geographic => Some("plan.geojson"),
            Self::Integration
            | Self::Svg
            | Self::ConnectionsSvg
            | Self::MaterialSvg
            | Self::MaterialJson
            | Self::Compact
            | Self::CompactGzip => None,
        }
    }
}

#[derive(Default)]
pub struct Outputs {
    files: Vec<(Artifact, PathBuf)>,
    svg_dir: Option<PathBuf>,
    external_profile: Option<PathBuf>,
    page: Option<u32>,
    pub compact: bool,
}

impl Outputs {
    /// An in-bundle timing file is created in the unpublished directory,
    /// alongside the exact set of files generated by this scan.
    pub fn staged_profile(
        &mut self,
        bundle: Option<&Path>,
        profile: &Path,
    ) -> Result<Option<PathBuf>, String> {
        preflight(
            self.files
                .iter()
                .map(|(_, p)| p.as_path())
                .chain(std::iter::once(profile)),
        )?;
        let path = absolute(profile)?;
        let file = key(&path);
        for directory in bundle.into_iter().chain(self.svg_dir.as_deref()) {
            if key(&absolute(directory)?).starts_with(&file) {
                return Err("stage profile clashes with an output directory".into());
            }
        }
        if let Some(dir) = &self.svg_dir
            && let Ok(relative) = file.strip_prefix(key(&absolute(dir)?))
            && let Some(first) = relative.components().next()
            && let Some(name) = first.as_os_str().to_str()
            && name
                .strip_prefix("page-")
                .and_then(|n| n.strip_suffix(".svg"))
                .is_some_and(|n| n.parse::<u32>().is_ok())
        {
            return Err("stage profile clashes with a page SVG".into());
        }
        if let Some(root) = bundle
            && let Some(relative) = relative_to(&absolute(root)?, &path)
        {
            return Ok(Some(relative));
        }
        self.external_profile = Some(profile.to_owned());
        Ok(None)
    }

    pub fn option(&mut self, flag: &str, value: &str) -> Result<bool, String> {
        let kind = match flag {
            "--json" => Artifact::Scan,
            "--placement" => Artifact::Placement,
            "--integration-json" => Artifact::Integration,
            "--structure" => Artifact::Structure,
            "--connections" => Artifact::Connections,
            "--connections-svg" => Artifact::ConnectionsSvg,
            "--material-svg" => Artifact::MaterialSvg,
            "--material-json" => Artifact::MaterialJson,
            "--geojson" => Artifact::Geographic,
            "--local-features" => Artifact::Local,
            "--svg" => Artifact::Svg,
            "--compact-scan" => Artifact::Compact,
            "--compact-scan-gzip" => Artifact::CompactGzip,
            "--svg-dir" if self.svg_dir.is_none() => {
                self.svg_dir = Some(value.into());
                return Ok(true);
            }
            "--page" if self.page.is_none() => {
                self.page = Some(
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("page must be positive")?,
                );
                return Ok(true);
            }
            _ => return Ok(false),
        };
        self.files.push((kind, value.into()));
        Ok(true)
    }

    pub fn write_with_extra(
        &self,
        scan: &Scan,
        bundle: Option<&Path>,
        geo: Option<[f64; 6]>,
        overlays: bool,
        extra: impl FnOnce(Option<&Path>) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.files.is_empty()
            && self.svg_dir.is_none()
            && self.page.is_none()
            && self.external_profile.is_none()
        {
            return match bundle {
                Some(path) => export::write_bundle_with_extra(scan, path, geo, overlays, |stage| {
                    extra(Some(stage))
                }),
                None => {
                    export::validate(scan)?;
                    extra(None)
                }
            };
        }
        let selected = match self.page {
            Some(n) => scan
                .pages
                .iter()
                .find(|p| p.page_number == n)
                .ok_or_else(|| format!("page {n} was not found"))?,
            None => scan.pages.first().ok_or("empty drawing")?,
        };
        let mut files: Vec<_> = self
            .files
            .iter()
            .map(|(kind, path)| (*kind, path.clone(), selected))
            .collect();
        if let Some(dir) = &self.svg_dir {
            files.extend(scan.pages.iter().map(|p| {
                (
                    Artifact::Svg,
                    dir.join(format!("page-{}.svg", p.page_number)),
                    p,
                )
            }));
        }
        preflight(files.iter().map(|(_, path, _)| path.as_path()))?;
        for (kind, _, _) in &files {
            if matches!(kind, Artifact::Geographic) && geo.is_none() {
                return Err("--geojson requires a known --geo-transform; use --local-features for drawing coordinates".into());
            }
        }
        let root = bundle.map(absolute).transpose()?;
        let mut external = Vec::new();
        let mut published = false;
        let write_files = |stage: Option<&Path>| {
            // All files refer to this same immutable, validated scan. Keep the
            // material projection local to this operation instead of replaying
            // placement separately for each JSON/SVG destination.
            let wants = |which: fn(Artifact) -> bool| files.iter().any(|(k, _, _)| which(*k));
            let with_view = wants(|k| matches!(k, Artifact::MaterialJson | Artifact::MaterialSvg));
            let with_integration = wants(|k| matches!(k, Artifact::Integration));
            let with_placement = wants(|k| matches!(k, Artifact::Placement));
            let shared =
                with_placement && (with_view || with_integration) || with_view && with_integration;
            let mut projections = if shared {
                Some(export::integration::Outputs::new(scan, with_view)?)
            } else {
                None
            };
            let mut material = None;
            let mut packet = None;
            // Integration consumes the projection, so stage it last. Output
            // collisions were rejected before any file or projection was made.
            let mut order: Vec<_> = files.iter().collect();
            order.sort_by_key(|(kind, _, _)| matches!(kind, Artifact::Integration));
            for (kind, path, p) in order {
                let dest = absolute(path)?;
                let file = match root
                    .as_deref()
                    .zip(stage)
                    .and_then(|(r, s)| relative_to(r, &dest).map(|relative| (relative, s)))
                {
                    Some((relative, s)) => {
                        if relative.as_os_str().is_empty() {
                            return Err("output file clashes with the bundle directory".into());
                        }
                        let standard_connection_svg = if scan
                            .pages
                            .first()
                            .is_some_and(|first| first.page_number == p.page_number)
                        {
                            "connections.svg".to_owned()
                        } else {
                            format!("page-{}-connections.svg", p.page_number)
                        };
                        let same_bundle_file =
                            kind.bundle_name().is_some_and(|n| relative == Path::new(n))
                                || (matches!(kind, Artifact::ConnectionsSvg)
                                    && relative == Path::new(&standard_connection_svg));
                        if same_bundle_file && s.join(&relative).is_file() {
                            continue;
                        }
                        let internal = s.join(relative);
                        fs::create_dir_all(internal.parent().ok_or("missing output parent")?)
                            .map_err(|e| e.to_string())?;
                        fs::File::create_new(&internal)
                            .map_err(|e| format!("{}: {e}", path.display()))?
                    }
                    None => {
                        let (temp, file) = stage_for(path)?;
                        external.push((temp, path.clone()));
                        file
                    }
                };
                if matches!(kind, Artifact::MaterialJson | Artifact::MaterialSvg)
                    && material.is_none()
                    && !shared
                {
                    material = Some(export::material_view::project(scan)?);
                }
                let mut writer = BufWriter::new(file);
                if shared && matches!(kind, Artifact::Integration) {
                    if let Some(projection) = projections.take() {
                        packet = Some(projection.into_integration()?);
                    }
                    write_json(
                        &mut writer,
                        packet.as_ref().ok_or("missing integration")?,
                        self.compact,
                    )?;
                    writer.flush().map_err(|e| e.to_string())?;
                } else if let Some(shared) = &projections
                    && matches!(kind, Artifact::Placement)
                {
                    write_json(&mut writer, shared.placement(), self.compact)?;
                    writer.flush().map_err(|e| e.to_string())?;
                } else {
                    let view = material
                        .as_ref()
                        .or_else(|| projections.as_ref()?.material.as_ref());
                    self.artifact(*kind, writer, scan, p, geo, view)?;
                }
            }
            extra(stage)?;
            // Match in-bundle profiling. Snapshot after projection and before
            // publication so a timing failure cannot leave a successful scan.
            if let Some(path) = &self.external_profile {
                let (temp, mut file) = stage_for(path)?;
                file.write_all(&openplantrace_rs::stage_profile::snapshot()?)
                    .and_then(|_| file.flush())
                    .map_err(|e| format!("writing stage profile {}: {e}", path.display()))?;
                drop(file);
                external.push((temp, path.clone()));
            }
            publish(&external)?;
            published = true;
            Ok(())
        };
        let result = match bundle {
            Some(path) => export::write_bundle_with_extra(scan, path, geo, overlays, |stage| {
                write_files(Some(stage))
            }),
            None => {
                export::validate(scan)?;
                write_files(None)
            }
        };
        if result.is_err() && published {
            for (_, path) in &external {
                let _ = fs::remove_file(path);
            }
        }
        result
    }

    fn artifact(
        &self,
        kind: Artifact,
        mut out: BufWriter<fs::File>,
        scan: &Scan,
        page: &PageScan,
        geo: Option<[f64; 6]>,
        material: Option<&export::material_view::MaterialView>,
    ) -> Result<(), String> {
        let json =
            |out: &mut BufWriter<fs::File>, v: &serde_json::Value| write_json(out, v, self.compact);
        match kind {
            Artifact::Scan => write_json(&mut out, scan, self.compact)?,
            Artifact::Integration => json(&mut out, &export::integration::project(scan)?)?,
            Artifact::Placement => json(&mut out, &export::placement(scan))?,
            Artifact::Structure => json(&mut out, &export::structure(scan))?,
            Artifact::Connections => json(&mut out, &export::connections(scan))?,
            Artifact::ConnectionsSvg => out
                .write_all(export::connections_svg(page).as_bytes())
                .map_err(|e| e.to_string())?,
            Artifact::MaterialJson => write_json(
                &mut out,
                material.ok_or("material projection was not prepared")?,
                self.compact,
            )?,
            Artifact::MaterialSvg => {
                let view = material.ok_or("material projection was not prepared")?;
                let projected = view
                    .pages
                    .iter()
                    .find(|p| p.page_number == page.page_number)
                    .ok_or("material view page not found")?;
                out.write_all(projected.svg(true).as_bytes())
                    .map_err(|e| e.to_string())?;
            }
            Artifact::Local => json(&mut out, &export::spatial(scan, None)?)?,
            Artifact::Geographic => json(&mut out, &export::spatial(scan, geo)?)?,
            Artifact::Svg => out
                .write_all(export::svg(page, true).as_bytes())
                .map_err(|e| e.to_string())?,
            Artifact::Compact => {
                write_json(&mut out, &openplantrace_rs::compact::encode(scan)?, true)?
            }
            Artifact::CompactGzip => {
                let value = openplantrace_rs::compact::encode(scan)?;
                let encoder = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
                let mut writer = BufWriter::new(encoder);
                write_json(&mut writer, &value, true)?;
                writer
                    .into_inner()
                    .map_err(|e| e.to_string())?
                    .finish()
                    .map_err(|e| e.to_string())?;
            }
        }
        out.flush().map_err(|e| e.to_string())
    }
}

/// Render the validated saved result without rescanning its original drawing.
pub fn material_view(args: Vec<String>) -> Result<(), String> {
    const HELP: &str =
        "material-view SCAN.json[.gz] --material-json NEW.json | --material-svg NEW.svg [--page N]";
    if args.iter().any(|v| v == "--help" || v == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let mut args = args.into_iter();
    let input = args.next().ok_or(HELP)?;
    let mut outputs = Outputs::default();
    while let Some(flag) = args.next() {
        if !matches!(
            flag.as_str(),
            "--material-json" | "--material-svg" | "--page"
        ) {
            return Err(format!("unsupported material-view option {flag}"));
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        if !outputs.option(&flag, &value)? {
            return Err(format!("repeated material-view option {flag}"));
        }
    }
    if outputs.files.is_empty() {
        return Err(HELP.into());
    }
    let value = super::validate::read_value(Path::new(&input))?;
    let value = if value["schemaVersion"] == openplantrace_rs::compact::NATIVE {
        openplantrace_rs::compact::decode(&value)?
    } else {
        value
    };
    let scan: Scan =
        serde_json::from_value(value).map_err(|e| format!("native source scan required: {e}"))?;
    outputs.write_with_extra(&scan, None, None, false, |_| Ok(()))
}

fn write_json(out: &mut impl Write, v: &impl Serialize, compact: bool) -> Result<(), String> {
    if compact {
        serde_json::to_writer(out, v)
    } else {
        serde_json::to_writer_pretty(out, v)
    }
    .map_err(|e| e.to_string())
}
