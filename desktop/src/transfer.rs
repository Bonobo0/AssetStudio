use crate::{audio, catalog::Kind, files};
use files::{Result, err, inside};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
};

const BUNDLE_MARKER: &str = "media-studio-bundle.json";
const MAX_FILE: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MEMBERS: usize = 2048;

fn managed_file(path: &Path) -> bool {
    let ext = files::extension(path);
    matches!(
        ext.as_str(),
        "prefab"
            | "wav"
            | "mp3"
            | "ogg"
            | "aif"
            | "aiff"
            | "mat"
            | "shader"
            | "hlsl"
            | "cginc"
            | "shadergraph"
            | "shadersubgraph"
            | "compute"
            | "raytrace"
            | "glslinc"
            | "unity"
            | "uxml"
            | "uss"
            | "asset"
            | "lighting"
            | "lightingdata"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "mixer"
            | "png"
            | "tif"
            | "tiff"
            | "jpeg"
            | "jpg"
            | "psd"
            | "tga"
            | "dds"
            | "exr"
            | "hdr"
            | "bmp"
            | "svg"
            | "fbx"
            | "obj"
            | "blend"
            | "rendertexture"
            | "cubemap"
            | "vfx"
            | "vfxoperator"
            | "vfxblock"
            | "spriteatlas"
            | "physicmaterial"
            | "physicsmaterial2d"
    )
}

fn text_with_dependencies(path: &Path) -> bool {
    let ext = files::extension(path);
    matches!(
        ext.as_str(),
        "prefab"
            | "mat"
            | "shader"
            | "hlsl"
            | "cginc"
            | "shadergraph"
            | "shadersubgraph"
            | "compute"
            | "raytrace"
            | "glslinc"
            | "unity"
            | "uxml"
            | "uss"
            | "asset"
            | "lighting"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "mixer"
            | "rendertexture"
            | "vfx"
            | "vfxoperator"
            | "vfxblock"
            | "spriteatlas"
    )
}

fn map_guids(root: &Path) -> Result<BTreeMap<String, String>> {
    let base = inside(root, "Assets")?;
    let mut result = BTreeMap::new();
    for meta in files::entries(&base).filter(|p| files::extension(p) == "meta") {
        if let Some(id) = files::guid_from_meta(&meta) {
            let path = files::slash(meta.strip_prefix(root).map_err(err)?);
            if let Some(path) = path.strip_suffix(".meta") {
                result.entry(id).or_insert_with(|| path.to_string());
            }
        }
    }
    Ok(result)
}

fn assert_guid(meta: &Path, target: &str, known: &BTreeMap<String, String>) -> Result<String> {
    let guid = files::guid_from_meta(meta)
        .ok_or_else(|| format!("Invalid Unity .meta: {}", meta.display()))?;
    if let Some(conflict) = known.get(&guid) {
        if conflict != target {
            return Err(format!(
                "Same Unity GUID already exists at {conflict}, not {target}."
            ));
        }
    }
    Ok(guid)
}

fn safe_name(path: &Path) -> Result<&str> {
    let filename = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Invalid filename")?;
    if filename.starts_with('.') {
        return Err("Hidden files are not imported.".into());
    }
    files::relative(filename)?;
    Ok(filename)
}

pub fn synthetic_audio(root: &Path) -> Result<Vec<String>> {
    const RATE: u32 = 44_100;
    let mut outputs = Vec::new();
    let mut plan = files::CopyPlan::new();
    let stage = tempfile::tempdir().map_err(err)?;
    for music in [false, true] {
        use std::io::{BufWriter, Write};
        let name = if music {
            "Music/DEMO_Glasshouse.wav"
        } else {
            "SFX/DEMO_Arc.wav"
        };
        let dest = format!("Assets/MediaStudioDesktop/Demo/{name}");
        let output = inside(root, &dest)?;
        outputs.push(dest);
        if output.exists() {
            audio::inspect(&output)?;
            continue;
        }
        let source = stage
            .path()
            .join(if music { "music.wav" } else { "sfx.wav" });
        let channels = if music { 2u16 } else { 1u16 };
        let frames = if music { RATE * 8 } else { RATE / 2 };
        let bytes = frames * channels as u32 * 2;
        let mut sink = BufWriter::new(fs::File::create(&source).map_err(err)?);
        let mut header = Vec::with_capacity(44);
        header.extend(b"RIFF");
        header.extend((36 + bytes).to_le_bytes());
        header.extend(b"WAVEfmt ");
        header.extend(16u32.to_le_bytes());
        header.extend(1u16.to_le_bytes());
        header.extend(channels.to_le_bytes());
        header.extend(RATE.to_le_bytes());
        header.extend((RATE * u32::from(channels) * 2).to_le_bytes());
        header.extend((channels * 2).to_le_bytes());
        header.extend(16u16.to_le_bytes());
        header.extend(b"data");
        header.extend(bytes.to_le_bytes());
        sink.write_all(&header).map_err(err)?;
        let tune = [
            60.0, 67.0, 71.0, 64.0, 57.0, 64.0, 69.0, 72.0, 53.0, 60.0, 65.0, 69.0, 55.0, 62.0,
            67.0, 71.0,
        ];
        let tone = |hz: f64, pos: f64| (std::f64::consts::TAU * hz * pos).sin();
        let write_sample = |sink: &mut BufWriter<fs::File>, x: f64| {
            let pcm = (x.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            sink.write_all(&pcm.to_le_bytes()).map_err(err)
        };
        for i in 0..frames {
            let t = i as f64 / RATE as f64;
            if music {
                let step = (t * 2.0) as usize;
                let phase = t - step as f64 / 2.0;
                let hz = 440.0 * 2.0f64.powf((tune[step] - 69.0) / 12.0);
                let root = 110.0 * 2.0f64.powf((tune[step / 4 * 4] - 69.0) / 12.0);
                let bell = (phase * 100.0).min(1.0)
                    * (-9.0 * phase).exp()
                    * (tone(hz, phase) + 0.14 * tone(2.01 * hz, phase));
                let bass = tone(root, phase) * tone(1.0, phase) * 0.16;
                let pan = 0.1 * (step as f64 * 1.65).sin();
                write_sample(&mut sink, bass + (0.32 + pan) * bell)?;
                write_sample(&mut sink, bass + (0.32 - pan) * bell)?;
            } else {
                let sweep = tone(400.0 + 980.0 * t, t);
                let env = (500.0 * t).min(1.0) * (-12.0 * t).exp() * ((0.5 - t) * 50.0).min(1.0);
                write_sample(&mut sink, env * (0.42 * sweep + 0.20 * tone(1200.0, t)))?;
            }
        }
        sink.flush().map_err(err)?;
        audio::inspect(&source)?;
        plan.add(source, output, None, MAX_FILE)?;
    }
    plan.execute()?;
    Ok(outputs)
}

pub fn import_files(root: &Path, source: &[PathBuf], kind: Kind) -> Result<Vec<String>> {
    if source.is_empty() || source.len() > 256 {
        return Err("Choose 1–256 media files.".into());
    }
    let known = map_guids(root)?;
    let mut imported = Vec::new();
    let mut copy = files::CopyPlan::new();
    let mut pending_guids = BTreeSet::new();
    let mut claimed = BTreeSet::new();
    for path in source {
        let ext = files::extension(path);
        if !kind.ext().contains(&ext.as_str()) || !managed_file(path) {
            return Err(format!(
                "{} cannot be imported in {}.",
                path.display(),
                kind.label()
            ));
        }
        if !path.is_file() {
            return Err(format!("No file: {}", path.display()));
        }
        let filename = safe_name(path)?;
        if kind.is_audio() {
            audio::inspect(path)?;
        }
        if kind == Kind::Vfx
            && !files::read_text(path, files::YAML_LIMIT)?
                .lines()
                .any(|line| line.starts_with("--- !u!198 "))
        {
            return Err(format!(
                "Not a native ParticleSystem prefab: {}",
                path.display()
            ));
        }
        let mut suffix = 0;
        let destination = loop {
            let label = if suffix == 0 {
                filename.to_string()
            } else {
                format!("{}-{suffix}.{}", files::stem(path), ext)
            };
            let rel = format!(
                "Assets/MediaStudioDesktop/Imported/{}/{label}",
                kind.import_folder()
            );
            let full = inside(root, &rel)?;
            if !full.exists() && !files::meta_path(&full).exists() && claimed.insert(full.clone()) {
                break rel;
            }
            suffix += 1;
            if suffix > 999 {
                return Err(format!("No free filename for {filename}."));
            }
        };
        let target = inside(root, &destination)?;
        let meta = files::meta_path(path);
        if meta.is_file() && !kind.is_audio() {
            let guid = assert_guid(&meta, &destination, &known)?;
            if !pending_guids.insert(guid) {
                return Err("Duplicate Unity GUID in imported files.".into());
            }
            copy.add(
                meta,
                inside(root, &format!("{destination}.meta"))?,
                None,
                files::META_LIMIT,
            )?;
        }
        copy.add(path.clone(), target, None, MAX_FILE)?;
        imported.push(destination);
    }
    copy.execute()?;
    Ok(imported)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bundle {
    version: u32,
    pub selection: Vec<String>,
    pub unresolved: Vec<String>,
    pub files: Vec<Member>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Member {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

fn include_paths<'a>(path: &str, source: &'a str) -> impl Iterator<Item = String> + 'a {
    let parent = Path::new(path)
        .parent()
        .map(files::slash)
        .unwrap_or_else(|| "Assets".into());
    source.lines().filter_map(move |line| {
        let line = line.trim_start().strip_prefix('#')?.trim_start();
        let rest = line
            .strip_prefix("include_with_pragmas")
            .or_else(|| line.strip_prefix("include"))?
            .trim_start();
        let p = rest.strip_prefix('"')?.split_once('"')?.0;
        if p.starts_with("Packages/") || p.starts_with("Unity") {
            return None;
        }
        Some(if p.starts_with("Assets/") {
            p.into()
        } else {
            format!("{parent}/{p}")
        })
    })
}

fn project_path(path: &str) -> Result<()> {
    files::relative(path)?;
    if !path.starts_with("Assets/") {
        return Err(format!("Not a Unity asset path: {path}"));
    }
    let leaf = Path::new(path.strip_suffix(".meta").unwrap_or(path));
    if !managed_file(leaf) {
        return Err(format!("Unsupported bundle member: {path}"));
    }
    Ok(())
}

pub fn export_bundle(root: &Path, path: &Path, selected: &[String]) -> Result<Bundle> {
    if selected.is_empty() {
        return Err("Nothing to export.".into());
    }
    let known = map_guids(root)?;
    let mut unresolved = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut files_to_copy = Vec::new();
    let mut queue: VecDeque<_> = selected.iter().cloned().collect();
    while let Some(item) = queue.pop_front() {
        if seen.contains(&item) {
            continue;
        }
        if project_path(&item).is_err() {
            if selected.contains(&item) {
                project_path(&item)?;
            }
            unresolved.insert(item);
            continue;
        }
        let path = inside(root, &item)?;
        if !path.is_file() {
            if selected.contains(&item) {
                return Err(format!("Selected asset unavailable: {item}"));
            }
            unresolved.insert(item);
            continue;
        }
        if files::lfs_size(&path).is_some() {
            if selected.contains(&item) {
                return Err(format!("Selected asset needs its Git LFS payload: {item}"));
            }
            unresolved.insert(format!("Git LFS payload: {item}"));
            continue;
        }
        seen.insert(item.clone());
        if seen.len() * 2 > MAX_MEMBERS {
            return Err("Bundle exceeds its asset count limit.".into());
        }
        if matches!(files::extension(&path).as_str(), "uxml" | "uss") {
            for dependency in crate::ui_studio::direct_dependencies(root, &item) {
                if inside(root, &dependency).is_ok_and(|file| file.is_file()) {
                    queue.push_back(dependency);
                } else {
                    unresolved.insert(dependency);
                }
            }
        }
        if text_with_dependencies(&path) {
            if let Ok(content) = files::read_text(&path, files::YAML_LIMIT) {
                for guid in files::guid_refs(&content) {
                    if guid == "0000000000000000f000000000000000"
                        || guid == "0000000000000000e000000000000000"
                    {
                        continue;
                    }
                    if let Some(next) = known.get(&guid) {
                        queue.push_back(next.clone());
                    } else {
                        unresolved.insert(format!("GUID {guid}"));
                    }
                }
                for next in include_paths(&item, &content) {
                    queue.push_back(next);
                }
            } else {
                unresolved.insert(format!("Opaque dependencies: {item}"));
            }
        }
        files_to_copy.push((item.clone(), path.clone()));
        let meta_rel = format!("{item}.meta");
        let meta = inside(root, &meta_rel)?;
        if meta.is_file() {
            files_to_copy.push((meta_rel, meta));
        }
    }
    // Creating the output directory itself is exclusive. On failure only the
    // newly constructed directory is removed; no prior material is touched.
    fs::create_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let outcome = (|| {
        let mut bundle = Bundle {
            version: 1,
            selection: selected.to_vec(),
            unresolved: unresolved.into_iter().collect(),
            files: Vec::new(),
        };
        let mut total = 0u64;
        for (rel, source) in files_to_copy {
            let dest = inside(path, &rel)?;
            let size = fs::metadata(&source).map_err(err)?.len();
            total += size;
            if size > MAX_FILE || total > MAX_TOTAL {
                return Err("Bundle exceeds its byte limit.".into());
            }
            files::copy_new(&source, &dest)?;
            let (sha256, bytes) = files::hash(&dest, MAX_FILE)?;
            bundle.files.push(Member {
                path: rel,
                sha256,
                bytes,
            });
        }
        bundle.files.sort_by(|a, b| a.path.cmp(&b.path));
        files::write_new(&path.join(BUNDLE_MARKER), &bundle)?;
        Ok(bundle)
    })();
    if outcome.is_err() {
        let _ = fs::remove_dir_all(path);
    }
    outcome
}

pub fn import_bundle(root: &Path, bundle_root: &Path) -> Result<(Bundle, usize)> {
    let raw = files::read(&inside(bundle_root, BUNDLE_MARKER)?, files::META_LIMIT)?;
    let bundle: Bundle = serde_json::from_slice(&raw).map_err(err)?;
    if bundle.version != 1 || bundle.files.is_empty() || bundle.files.len() > MAX_MEMBERS {
        return Err("Unsupported or empty asset bundle.".into());
    }
    let known = map_guids(root)?;
    let mut seen = BTreeSet::new();
    let mut guids = BTreeSet::new();
    let mut size = 0_u64;
    let mut copy = files::CopyPlan::new();
    for member in &bundle.files {
        project_path(&member.path)?;
        let normalized = member.path.to_ascii_lowercase();
        if !seen.insert(normalized) {
            return Err(format!("Duplicate bundle member: {}", member.path));
        }
        if member.bytes > MAX_FILE
            || member.sha256.len() != 64
            || !member.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(format!("Invalid bundle hash or size: {}", member.path));
        }
        size += member.bytes;
        if size > MAX_TOTAL {
            return Err("Bundle exceeds its byte limit.".into());
        }
        let source = inside(bundle_root, &member.path)?;
        if let Some(target) = member.path.strip_suffix(".meta") {
            let guid = assert_guid(&source, target, &known)?;
            if !guids.insert(guid) {
                return Err("Duplicate GUID in bundle.".into());
            }
        }
        let target = inside(root, &member.path)?;
        copy.add(
            source,
            target,
            Some((&member.sha256, member.bytes)),
            MAX_FILE,
        )?;
    }
    for s in &bundle.selection {
        project_path(s)?;
        if !seen.contains(&s.to_ascii_lowercase()) {
            return Err(format!("Selection is not present in bundle: {s}"));
        }
    }
    let count = copy.execute()?;
    Ok((bundle, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_preserves_material_dependency_and_never_overwrites() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        fs::create_dir(local.path().join("Assets")).unwrap();
        fs::create_dir(remote.path().join("Assets")).unwrap();
        let prefab = "Assets/A.prefab";
        let mat = "Assets/M.mat";
        let guid = "11111111111111111111111111111111";
        fs::write(
            local.path().join(prefab),
            format!("--- !u!198 &1\n  data: {{guid: {guid}, fileID: 1}}\n"),
        )
        .unwrap();
        fs::write(local.path().join(mat), "material").unwrap();
        fs::write(
            local.path().join(format!("{mat}.meta")),
            format!("fileFormatVersion: 2\nguid: {guid}\n"),
        )
        .unwrap();
        let bundle = local.path().join("test.media-studio");
        let output = export_bundle(local.path(), &bundle, &[prefab.into()]).unwrap();
        assert_eq!(output.files.len(), 3);
        assert_eq!(import_bundle(remote.path(), &bundle).unwrap().1, 3);
        assert_eq!(import_bundle(remote.path(), &bundle).unwrap().1, 0);
        fs::write(remote.path().join(mat), "user edits").unwrap();
        assert!(import_bundle(remote.path(), &bundle).is_err());
        assert_eq!(
            fs::read_to_string(remote.path().join(mat)).unwrap(),
            "user edits"
        );
    }

    #[test]
    fn bundle_detects_mutation_before_copying() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        create_fixture(local.path(), "X.mat", "initial");
        fs::create_dir(remote.path().join("Assets")).unwrap();
        let path = local.path().join("sample.media-studio");
        export_bundle(local.path(), &path, &["Assets/X.mat".into()]).unwrap();
        fs::write(path.join("Assets/X.mat"), "changed").unwrap();
        assert!(import_bundle(remote.path(), &path).is_err());
        assert!(!remote.path().join("Assets/X.mat").exists());
    }

    fn create_fixture(root: &Path, name: &str, data: &str) {
        let dir = root.join("Assets");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(name), data).unwrap();
    }
}
