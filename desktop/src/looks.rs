//! Unity text asset inspection. Local file IDs, GUIDs and untouched YAML bytes are preserved.
//! No field parser or preview attempts to substitute for Unity's importer.
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

const MAX_TEXT: u64 = 12 * 1024 * 1024;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum LookKind {
    Vfx,
    Shader,
    Material,
    Scene,
    LightingAsset,
}
impl LookKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Vfx => "Particle prefab",
            Self::Shader => "Shader source / graph",
            Self::Material => "Material",
            Self::Scene => "Scene lighting",
            Self::LightingAsset => "Lighting / render asset",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LookEntry {
    pub relative_path: PathBuf,
    pub name: String,
    pub kind: LookKind,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct LookDetails {
    pub summary: Vec<(String, String)>,
    pub objects: Vec<LookObject>,
    pub asset_guids: Vec<String>,
    pub includes: Vec<String>,
    pub source: Option<String>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct LookObject {
    pub name: String,
    pub fields: Vec<(String, String)>,
    pub edits: Vec<FieldEdit>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Rule {
    Number { min: f64, max: f64 },
    Integer { min: i64, max: i64 },
    Bool,
    Tuple,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FieldEdit {
    pub label: String,
    pub original: String,
    pub value: String,
    pub rule: Rule,
    span: Range<usize>,
}
impl FieldEdit {
    pub fn changed(&self) -> bool {
        self.value != self.original
    }
    pub fn valid(&self) -> bool {
        use Rule::*;
        match self.rule {
            Number { min, max } => self
                .value
                .parse::<f64>()
                .is_ok_and(|v| v.is_finite() && (min..=max).contains(&v)),
            Integer { min, max } => self
                .value
                .parse::<i64>()
                .is_ok_and(|v| (min..=max).contains(&v)),
            Bool => matches!(self.value.as_str(), "0" | "1"),
            Tuple => tuple(&self.original)
                .zip(tuple(&self.value))
                .is_some_and(|(old, new)| {
                    old.len() == new.len()
                        && old.iter().zip(new).all(|((key, _), (other, value))| {
                            *key == other && value.is_finite() && value.abs() <= 1e10
                        })
                }),
        }
    }
}

pub(crate) fn tuple(value: &str) -> Option<Vec<(&str, f64)>> {
    let body = value.strip_prefix('{')?.strip_suffix('}')?;
    if body.is_empty() || body.contains(['\n', '\r']) {
        return None;
    }
    body.split(',')
        .map(|component| {
            let (key, value) = component.split_once(':')?;
            if !matches!(key.trim(), "x" | "y" | "z" | "w" | "r" | "g" | "b" | "a") {
                return None;
            }
            let number: f64 = value.trim().parse().ok()?;
            number.is_finite().then_some((key.trim(), number))
        })
        .collect()
}

pub(crate) fn root_relative(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err("An asset path must be relative to the workspace.".into());
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("Open workspace: {e}"))?;
    let resolved = canonical_root
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("{}: {e}", relative.display()))?;
    if !resolved.starts_with(&canonical_root) || !resolved.is_file() {
        return Err("Asset must be a file within the workspace.".into());
    }
    Ok(resolved)
}

pub(crate) fn read_bounded(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_TEXT {
        return Err(format!(
            "Asset is larger than the {} MiB text inspection limit.",
            MAX_TEXT / 1024 / 1024
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_TEXT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_TEXT {
        return Err("Asset grew beyond the text inspection limit.".into());
    }
    let source = String::from_utf8(bytes)
        .map_err(|_| "Binary Unity asset. Open it in Unity.".to_string())?;
    if source.as_bytes().contains(&0) {
        return Err("Binary Unity asset. Open it in Unity.".to_string());
    }
    if source.starts_with("version https://git-lfs.github.com/spec/v1") {
        return Err("Git LFS pointer only. Fetch the asset payload before opening it.".into());
    }
    Ok(source)
}

pub(crate) fn walk(root: &Path) -> Result<Vec<PathBuf>, String> {
    let canonical = root
        .canonicalize()
        .map_err(|e| format!("Open workspace: {e}"))?;
    let assets = canonical.join("Assets");
    let start = if fs::symlink_metadata(&assets).is_ok_and(|meta| meta.is_dir()) {
        assets
    } else {
        canonical
    };
    let mut paths = Vec::new();
    let mut pending = vec![start];
    while let Some(next) = pending.pop() {
        let iter = fs::read_dir(&next).map_err(|e| format!("{}: {e}", next.display()))?;
        for child in iter {
            let child = child.map_err(|e| e.to_string())?;
            let name = child.file_name();
            let Some(name) = name.to_str() else { continue };
            let kind = child.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() || name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                if !matches!(
                    name,
                    "Library"
                        | "Logs"
                        | "Temp"
                        | "UserSettings"
                        | "target"
                        | "node_modules"
                        | "desktop"
                ) {
                    pending.push(child.path());
                }
            } else if kind.is_file() {
                paths.push(child.path());
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn discover(root: &Path) -> Result<Vec<LookEntry>, String> {
    let canonical = root.canonicalize().map_err(|e| e.to_string())?;
    let mut output = Vec::new();
    let mut prefabs = Vec::new();
    for path in walk(root)? {
        let ext = extension(&path);
        let name = path
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or_default()
            .to_owned();
        let kind = match ext.as_str() {
            "shader" | "shadergraph" | "shadersubgraph" | "hlsl" | "cginc" | "compute" => {
                LookKind::Shader
            }
            "mat" => LookKind::Material,
            "unity" => LookKind::Scene,
            "prefab" => {
                let Ok(source) = read_bounded(&path) else {
                    continue;
                };
                let direct = has_unity_doc(&source, "198");
                let lighting =
                    has_unity_doc(&source, "108") || source.contains("\n  sharedProfile:");
                let dependencies = source
                    .lines()
                    .filter_map(|line| line.trim_start().strip_prefix("m_SourcePrefab:"))
                    .flat_map(guids)
                    .collect::<Vec<_>>();
                let guid = crate::files::inside(
                    &canonical,
                    &crate::files::slash(
                        crate::files::meta_path(&path)
                            .strip_prefix(&canonical)
                            .map_err(|e| e.to_string())?,
                    ),
                )
                .ok()
                .and_then(|meta| crate::files::guid_from_meta(&meta));
                prefabs.push((path, name, guid, direct, lighting, dependencies));
                continue;
            }
            "lighting" | "lightingdata" => LookKind::LightingAsset,
            "asset"
                if name.to_ascii_lowercase().as_str().contains("volume")
                    || ["profile", "renderer", "rpasset", "lighting", "pipeline"]
                        .iter()
                        .any(|key| name.to_ascii_lowercase().contains(key)) =>
            {
                LookKind::LightingAsset
            }
            "asset" => {
                let Ok(source) = read_bounded(&path) else {
                    continue;
                };
                if source.contains("\n  m_RendererDataList:") || source.contains("\n  m_RendererFeatures:")
                    || source.contains("LightingSettings:") || source.contains("\n  components:")
                    && source.contains("\n  m_OverrideState:")
                    || source.contains("\n    m_OverrideState:") && source.contains("\n  components:")
                    || source.contains("\n  m_Script: {fileID: 11500000, guid: d7fd9488000d3734a9e00ee676215985, type: 3}")
                { LookKind::LightingAsset }
                else { continue }
            }
            _ => continue,
        };
        if let Ok(relative_path) = path.strip_prefix(&canonical) {
            output.push(LookEntry {
                relative_path: relative_path.to_owned(),
                name,
                kind,
            });
        }
    }
    let mut parents = std::collections::HashMap::<String, Vec<usize>>::new();
    let mut queue = std::collections::VecDeque::new();
    let mut has_vfx = vec![false; prefabs.len()];
    for (i, (_, _, _, direct, _, dependencies)) in prefabs.iter().enumerate() {
        for guid in dependencies {
            parents.entry(guid.clone()).or_default().push(i);
        }
        if *direct {
            has_vfx[i] = true;
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        if let Some(parents) = prefabs[i].2.as_ref().and_then(|guid| parents.get(guid)) {
            for &index in parents {
                if !has_vfx[index] {
                    has_vfx[index] = true;
                    queue.push_back(index);
                }
            }
        }
    }
    for ((path, name, _, _, lighting, _), is_vfx) in prefabs.into_iter().zip(has_vfx) {
        let kind = if is_vfx {
            LookKind::Vfx
        } else if lighting {
            LookKind::Scene
        } else {
            continue;
        };
        if let Ok(relative_path) = path.strip_prefix(&canonical) {
            output.push(LookEntry {
                relative_path: relative_path.to_owned(),
                name,
                kind,
            });
        }
    }
    output.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });
    Ok(output)
}

fn has_unity_doc(source: &str, class_id: &str) -> bool {
    let needle = format!("--- !u!{class_id} &");
    source.lines().any(|line| line.starts_with(&needle))
}

#[derive(Clone, Debug)]
pub(crate) struct YLine<'a> {
    pub(crate) body: &'a str,
    offset: usize,
}
#[derive(Clone, Debug)]
pub(crate) struct YDoc<'a> {
    pub(crate) id: &'a str,
    pub(crate) file_id: &'a str,
    pub(crate) stripped: bool,
    pub(crate) lines: Vec<YLine<'a>>,
}
pub(crate) type Scope = Range<usize>;
impl<'a> YDoc<'a> {
    pub(crate) fn root(&self) -> Scope {
        0..self.lines.len()
    }
    fn field(&self, scope: Scope, level: usize, name: &str) -> Option<usize> {
        scope
            .filter(|&i| self.key(i, level).is_some_and(|(key, _)| key == name))
            .next()
    }
    pub(crate) fn key(&self, index: usize, level: usize) -> Option<(&'a str, &'a str)> {
        let line = self.lines.get(index)?.body;
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() != level {
            return None;
        }
        let (k, v) = trimmed.split_once(':')?;
        Some((k.strip_prefix("- ").unwrap_or(k), v.trim()))
    }
    pub(crate) fn value(&self, scope: Scope, level: usize, name: &str) -> Option<&'a str> {
        let i = self.field(scope, level, name)?;
        self.key(i, level).map(|(_, value)| value)
    }
    /// Unity uses indentation-less block sequences. Include dash entries at parent depth.
    pub(crate) fn block(&self, scope: Scope, level: usize, name: &str) -> Option<Scope> {
        let end = scope.end;
        let start = self.field(scope, level, name)? + 1;
        let end = (start..end)
            .find(|&i| {
                let line = self.lines[i].body;
                let trimmed = line.trim_start_matches(' ');
                let indent = line.len() - trimmed.len();
                !trimmed.is_empty()
                    && (indent < level || indent == level && !trimmed.starts_with("- "))
            })
            .unwrap_or(end);
        Some(start..end)
    }
    pub(crate) fn top(&self, name: &str) -> Option<&'a str> {
        self.value(self.root(), 2, name)
    }
    pub(crate) fn object_id(&self) -> Option<&'a str> {
        self.top("m_GameObject")?
            .strip_prefix("{fileID: ")?
            .strip_suffix('}')
    }
    fn entry(&self, index: usize, label: impl Into<String>, rule: Rule) -> Option<FieldEdit> {
        let line = self.lines.get(index)?;
        let start = line.body.find(':')? + 1;
        let rest = line.body.get(start..)?;
        let value = rest.trim();
        let start = line.offset + start + rest.len() - rest.trim_start().len();
        if value.is_empty() {
            return None;
        }
        let edit = FieldEdit {
            label: label.into(),
            original: value.to_owned(),
            value: value.to_owned(),
            rule,
            span: start..start + value.len(),
        };
        edit.valid().then_some(edit)
    }
    fn edit(
        &self,
        scope: Scope,
        level: usize,
        name: &str,
        label: &str,
        rule: Rule,
    ) -> Option<FieldEdit> {
        self.entry(self.field(scope, level, name)?, label, rule)
    }
    fn root_edit(&self, name: &str, label: &str, rule: Rule) -> Option<FieldEdit> {
        self.edit(self.root(), 2, name, label, rule)
    }
}

pub(crate) fn docs(source: &str) -> Vec<YDoc<'_>> {
    let mut docs = Vec::<YDoc<'_>>::new();
    let mut offset = 0;
    for raw in source.split_inclusive('\n') {
        let body = raw.trim_end_matches(['\r', '\n']);
        if let Some(header) = body.strip_prefix("--- !u!") {
            if let Some((id, file_id)) = header.split_once(" &") {
                let mut fields = file_id.split_whitespace();
                let file_id = fields.next().unwrap_or_default();
                docs.push(YDoc {
                    id,
                    file_id,
                    stripped: fields.next() == Some("stripped"),
                    lines: Vec::new(),
                });
            }
        } else if let Some(doc) = docs.last_mut() {
            doc.lines.push(YLine { body, offset });
        }
        offset += raw.len();
    }
    docs
}

pub(crate) fn guids(source: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for (_, after) in source
        .match_indices("guid:")
        .map(|(i, _)| source.split_at(i + 5))
        .chain(
            source
                .match_indices("\"guid\":")
                .map(|(i, _)| source.split_at(i + 7)),
        )
    {
        let after = after.trim_start().trim_start_matches('"');
        if let Some(id) = after.get(..32) {
            if id.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !after
                    .as_bytes()
                    .get(32)
                    .is_some_and(|b| b.is_ascii_hexdigit())
                && id.bytes().any(|b| b != b'0')
            {
                set.insert(id.to_ascii_lowercase());
            }
        }
    }
    set.into_iter().collect()
}

fn shader_includes(source: &str) -> Vec<String> {
    let mut includes = BTreeSet::new();
    for line in source.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("#include") {
            let rest = rest.trim_start_matches("_with_pragmas").trim_start();
            let value = rest
                .strip_prefix('"')
                .and_then(|s| s.split('"').next())
                .or_else(|| rest.strip_prefix('<').and_then(|s| s.split('>').next()));
            if let Some(value) = value.filter(|s| !s.is_empty()) {
                includes.insert(value.to_owned());
            }
        }
    }
    includes.into_iter().collect()
}

fn str_fields(doc: &YDoc<'_>, scope: Scope, level: usize, keys: &[&str]) -> Vec<(String, String)> {
    keys.iter()
        .filter_map(|key| {
            Some((
                (*key).to_owned(),
                doc.value(scope.clone(), level, key)?.to_owned(),
            ))
        })
        .collect()
}
const NUMBER: Rule = Rule::Number {
    min: -1e10,
    max: 1e10,
};
const POSITIVE: Rule = Rule::Number { min: 0., max: 1e8 };
const UNIT: Rule = Rule::Number { min: 0., max: 1. };
const BOOL: Rule = Rule::Bool;
const COUNT: Rule = Rule::Integer {
    min: 0,
    max: 1_000_000,
};

fn standard_edits(doc: &YDoc<'_>, specs: &[(&str, &str, Rule)]) -> Vec<FieldEdit> {
    specs
        .iter()
        .filter_map(|(key, name, rule)| doc.root_edit(key, name, *rule))
        .collect()
}

fn curve_edits(
    doc: &YDoc<'_>,
    scope: Scope,
    level: usize,
    key: &str,
    label: &str,
    rule: Rule,
) -> Vec<FieldEdit> {
    let Some(curve) = doc.block(scope, level, key) else {
        return vec![];
    };
    let minmax = doc
        .value(curve.clone(), level + 2, "minMaxState")
        .unwrap_or("0");
    let mut result = Vec::new();
    if let Some(edit) = doc.edit(
        curve.clone(),
        level + 2,
        "scalar",
        &format!(
            "{label}{}",
            match minmax {
                "3" => " max",
                "1" | "2" => " curve multiplier",
                _ => "",
            }
        ),
        rule,
    ) {
        result.push(edit);
    }
    if minmax == "3" {
        if let Some(edit) = doc.edit(curve, level + 2, "minScalar", &format!("{label} min"), rule) {
            result.push(edit);
        }
    }
    result
}

fn vfx_object(doc: &YDoc<'_>, name: &str) -> LookObject {
    let mut fields = str_fields(
        doc,
        doc.root(),
        2,
        &[
            "lengthInSec",
            "simulationSpeed",
            "looping",
            "autoRandomSeed",
        ],
    );
    fields.push(("Local file ID".into(), doc.file_id.to_owned()));
    let modules = doc
        .root()
        .filter_map(|i| {
            let (key, _) = doc.key(i, 2)?;
            if !key.ends_with("Module") {
                return None;
            }
            let block = doc.block(doc.root(), 2, key)?;
            (doc.value(block, 4, "enabled") == Some("1")).then_some(key)
        })
        .collect::<Vec<_>>();
    fields.push(("Enabled modules".into(), modules.join(", ")));
    let mut edits = standard_edits(
        doc,
        &[
            (
                "lengthInSec",
                "Duration (s)",
                Rule::Number {
                    min: 0.001,
                    max: 100_000.,
                },
            ),
            ("simulationSpeed", "Simulation speed", POSITIVE),
            ("looping", "Loop", BOOL),
            ("prewarm", "Prewarm", BOOL),
            ("playOnAwake", "Play on awake", BOOL),
        ],
    );
    edits.extend(curve_edits(
        doc,
        doc.root(),
        2,
        "startDelay",
        "Delay (s)",
        POSITIVE,
    ));
    if let Some(initial) = doc.block(doc.root(), 2, "InitialModule") {
        for (key, label, rule) in [
            ("startLifetime", "Lifetime (s)", POSITIVE),
            ("startSpeed", "Initial speed", NUMBER),
            ("startSize", "Initial size", POSITIVE),
            ("startSizeY", "Initial size Y", POSITIVE),
            ("startSizeZ", "Initial size Z", POSITIVE),
            ("gravityModifier", "Gravity modifier", NUMBER),
        ] {
            edits.extend(curve_edits(doc, initial.clone(), 4, key, label, rule));
        }
        edits.extend(doc.edit(
            initial.clone(),
            4,
            "maxNumParticles",
            "Maximum particles",
            COUNT,
        ));
        if let Some(color) = doc.block(initial, 4, "startColor") {
            edits.extend(doc.edit(
                color.clone(),
                6,
                "maxColor",
                "Start color / max",
                Rule::Tuple,
            ));
            if doc.value(color.clone(), 6, "minMaxState") == Some("2") {
                edits.extend(doc.edit(color, 6, "minColor", "Start color min", Rule::Tuple));
            }
        }
    }
    if let Some(emission) = doc.block(doc.root(), 2, "EmissionModule") {
        edits.extend(doc.edit(emission.clone(), 4, "enabled", "Emission enabled", BOOL));
        edits.extend(curve_edits(
            doc,
            emission.clone(),
            4,
            "rateOverTime",
            "Rate over time",
            POSITIVE,
        ));
        edits.extend(curve_edits(
            doc,
            emission.clone(),
            4,
            "rateOverDistance",
            "Rate over distance",
            POSITIVE,
        ));
        for (i, scope) in burst_scopes(doc, emission).into_iter().enumerate() {
            edits.extend(doc.edit(
                scope.clone(),
                6,
                "time",
                &format!("Burst {} time", i + 1),
                POSITIVE,
            ));
            edits.extend(curve_edits(
                doc,
                scope.clone(),
                6,
                "countCurve",
                &format!("Burst {} count", i + 1),
                POSITIVE,
            ));
            edits.extend(doc.edit(
                scope.clone(),
                6,
                "cycleCount",
                &format!("Burst {} cycles", i + 1),
                COUNT,
            ));
            edits.extend(doc.edit(
                scope.clone(),
                6,
                "repeatInterval",
                &format!("Burst {} interval", i + 1),
                POSITIVE,
            ));
            edits.extend(doc.edit(
                scope,
                6,
                "probability",
                &format!("Burst {} probability", i + 1),
                UNIT,
            ));
        }
    }
    if let Some(shape) = doc.block(doc.root(), 2, "ShapeModule") {
        edits.extend(doc.edit(shape.clone(), 4, "enabled", "Shape enabled", BOOL));
        edits.extend(doc.edit(
            shape.clone(),
            4,
            "angle",
            "Shape angle",
            Rule::Number { min: 0., max: 360. },
        ));
        edits.extend(doc.edit(
            shape.clone(),
            4,
            "radiusThickness",
            "Shape radius thickness",
            UNIT,
        ));
        if let Some(radius) = doc.block(shape.clone(), 4, "radius") {
            edits.extend(doc.edit(radius, 6, "value", "Shape radius", POSITIVE));
        }
        fields.extend(
            str_fields(doc, shape, 4, &["type"])
                .into_iter()
                .map(|(_, v)| ("Shape code".into(), v)),
        );
    }
    for (module, label) in [
        ("SizeModule", "Size over lifetime"),
        ("ColorModule", "Color over lifetime"),
        ("NoiseModule", "Noise"),
        ("CollisionModule", "Collision"),
        ("SubModule", "Sub emitters"),
        ("TrailModule", "Trails"),
    ] {
        if let Some(block) = doc.block(doc.root(), 2, module) {
            edits.extend(doc.edit(block, 4, "enabled", &format!("{label} enabled"), BOOL));
        }
    }
    LookObject {
        name: name.to_owned(),
        fields,
        edits,
    }
}

pub(crate) fn burst_scopes(doc: &YDoc<'_>, emission: Scope) -> Vec<Scope> {
    let Some(bursts) = doc.block(emission, 4, "m_Bursts") else {
        return Vec::new();
    };
    let starts = bursts
        .clone()
        .filter(|&i| doc.lines[i].body.starts_with("    - "))
        .collect::<Vec<_>>();
    starts
        .iter()
        .enumerate()
        .map(|(index, start)| *start + 1..starts.get(index + 1).copied().unwrap_or(bursts.end))
        .collect()
}

fn material_object(doc: &YDoc<'_>) -> LookObject {
    let fields = str_fields(
        doc,
        doc.root(),
        2,
        &[
            "m_Shader",
            "m_Parent",
            "m_CustomRenderQueue",
            "m_LightmapFlags",
        ],
    );
    let mut edits = standard_edits(
        doc,
        &[
            (
                "m_CustomRenderQueue",
                "Custom render queue",
                Rule::Integer { min: -1, max: 5000 },
            ),
            ("m_EnableInstancingVariants", "GPU instancing", BOOL),
            ("m_DoubleSidedGI", "Double-sided GI", BOOL),
        ],
    );
    if let Some(saved) = doc.block(doc.root(), 2, "m_SavedProperties") {
        // Render-state values/keywords should be changed through Unity's native shader inspector.
        for (container, rule) in [
            ("m_Floats", NUMBER),
            (
                "m_Ints",
                Rule::Integer {
                    min: i32::MIN as i64,
                    max: i32::MAX as i64,
                },
            ),
            ("m_Colors", Rule::Tuple),
        ] {
            if let Some(block) = doc.block(saved.clone(), 4, container) {
                for i in block {
                    let Some((key, _)) = doc.key(i, 4) else {
                        continue;
                    };
                    if !key.starts_with('_')
                        || matches!(
                            key,
                            "_Surface"
                                | "_Blend"
                                | "_ZWrite"
                                | "_ZWriteControl"
                                | "_Cull"
                                | "_SrcBlend"
                                | "_DstBlend"
                                | "_SrcBlendAlpha"
                                | "_DstBlendAlpha"
                                | "_BlendOp"
                                | "_AlphaClip"
                                | "_AlphaToMask"
                                | "_ReceiveShadows"
                                | "_QueueControl"
                                | "_QueueOffset"
                        )
                    {
                        continue;
                    }
                    edits.extend(doc.entry(i, key, rule));
                }
            }
        }
    }
    LookObject {
        name: doc.top("m_Name").unwrap_or("Material").to_owned(),
        fields,
        edits,
    }
}

fn scene_objects(docs: &[YDoc<'_>], names: &HashMap<&str, &str>) -> Vec<LookObject> {
    docs.iter()
        .filter_map(|doc| {
            let tag = doc
                .object_id()
                .and_then(|id| names.get(id).copied())
                .unwrap_or("");
            let light = doc.id == "108";
            let render = doc.id == "104";
            let bake = matches!(doc.id, "157" | "850595691");
            let volume = doc.id == "114" && doc.top("sharedProfile").is_some();
            let urp_light = doc.id == "114"
                && doc.top("m_GameObject").is_some()
                && (doc.top("m_AdditionalLightsShadowResolutionTier").is_some()
                    || doc.top("m_CustomShadowLayers").is_some());
            if !light && !render && !bake && !volume && !urp_light {
                return None;
            }
            let title = if light {
                match doc.top("m_Type").unwrap_or("") {
                    "0" => "Spot light",
                    "1" => "Directional light",
                    "2" => "Point light",
                    "3" | "4" => "Area light",
                    _ => "Light",
                }
            } else if volume {
                "Volume"
            } else if render {
                "Environment / render settings"
            } else if urp_light {
                "URP additional light data"
            } else {
                "Baking settings"
            };
            let name = if tag.is_empty() {
                title.to_owned()
            } else {
                format!("{tag} · {title}")
            };
            let mut fields = vec![("Local file ID".into(), doc.file_id.to_owned())];
            let mut edits = Vec::new();
            if light {
                fields.extend(str_fields(
                    doc,
                    doc.root(),
                    2,
                    &[
                        "m_Type",
                        "m_RenderingLayerMask",
                        "m_Lightmapping",
                        "m_Cookie",
                    ],
                ));
                edits.extend(standard_edits(
                    doc,
                    &[
                        ("m_Enabled", "Enabled", BOOL),
                        ("m_Color", "Color (RGBA)", Rule::Tuple),
                        ("m_Intensity", "Intensity", POSITIVE),
                        ("m_Range", "Range", POSITIVE),
                        (
                            "m_SpotAngle",
                            "Spot angle",
                            Rule::Number { min: 0., max: 179. },
                        ),
                        (
                            "m_InnerSpotAngle",
                            "Inner angle",
                            Rule::Number { min: 0., max: 179. },
                        ),
                        ("m_UseColorTemperature", "Use color temperature", BOOL),
                        (
                            "m_ColorTemperature",
                            "Temperature (K)",
                            Rule::Number {
                                min: 1000.,
                                max: 20000.,
                            },
                        ),
                        ("m_BounceIntensity", "Bounce intensity", POSITIVE),
                    ],
                ));
                if let Some(shadows) = doc.block(doc.root(), 2, "m_Shadows") {
                    edits.extend(doc.edit(
                        shadows.clone(),
                        4,
                        "m_Type",
                        "Shadows: 0 none / 1 hard / 2 soft",
                        Rule::Integer { min: 0, max: 2 },
                    ));
                    edits.extend(doc.edit(shadows, 4, "m_Strength", "Shadow strength", UNIT));
                }
            } else if volume {
                fields.extend(str_fields(doc, doc.root(), 2, &["sharedProfile"]));
                edits.extend(standard_edits(
                    doc,
                    &[
                        ("m_Enabled", "Enabled", BOOL),
                        ("isGlobal", "Global", BOOL),
                        ("priority", "Priority", NUMBER),
                        ("blendDistance", "Blend distance", POSITIVE),
                        ("weight", "Weight", UNIT),
                    ],
                ));
            } else if render {
                fields.extend(str_fields(
                    doc,
                    doc.root(),
                    2,
                    &[
                        "m_AmbientMode",
                        "m_SkyboxMaterial",
                        "m_Sun",
                        "m_CustomReflection",
                        "m_DefaultReflectionMode",
                    ],
                ));
                edits.extend(standard_edits(
                    doc,
                    &[
                        ("m_Fog", "Fog enabled", BOOL),
                        ("m_FogColor", "Fog color", Rule::Tuple),
                        ("m_FogDensity", "Fog density", POSITIVE),
                        ("m_LinearFogStart", "Linear fog start", NUMBER),
                        ("m_LinearFogEnd", "Linear fog end", NUMBER),
                        ("m_AmbientSkyColor", "Ambient sky color", Rule::Tuple),
                        (
                            "m_AmbientEquatorColor",
                            "Ambient equator color",
                            Rule::Tuple,
                        ),
                        ("m_AmbientGroundColor", "Ambient ground color", Rule::Tuple),
                        ("m_AmbientIntensity", "Ambient intensity", POSITIVE),
                        ("m_ReflectionIntensity", "Reflection intensity", POSITIVE),
                    ],
                ));
            } else if urp_light {
                fields.extend(str_fields(
                    doc,
                    doc.root(),
                    2,
                    &[
                        "m_LightLayerMask",
                        "m_ShadowLayerMask",
                        "m_AdditionalLightsShadowResolutionTier",
                        "m_CustomShadowLayers",
                    ],
                ));
            } else {
                fields.extend(str_fields(
                    doc,
                    doc.root(),
                    2,
                    &["m_LightingDataAsset", "m_LightingSettings", "m_BakeBackend"],
                ));
            }
            if light
                && let Some(transform) = docs
                    .iter()
                    .find(|t| t.id == "4" && t.object_id() == doc.object_id())
            {
                for (key, title) in [
                    ("m_LocalPosition", "Local position"),
                    ("m_LocalRotation", "Local rotation (quaternion)"),
                ] {
                    if let Some(value) = transform.top(key) {
                        fields.push((title.into(), value.into()));
                    }
                }
                edits.extend(transform.root_edit(
                    "m_LocalPosition",
                    "Local position (XYZ)",
                    Rule::Tuple,
                ));
            }
            Some(LookObject {
                name,
                fields,
                edits,
            })
        })
        .collect()
}

fn lighting_object(doc: &YDoc<'_>) -> Option<LookObject> {
    let name = doc.top("m_Name").unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let fields = str_fields(
        doc,
        doc.root(),
        2,
        &[
            "m_Script",
            "m_RendererDataList",
            "m_DefaultRendererIndex",
            "components",
        ],
    );
    let mut edits = standard_edits(doc, &[("active", "Component active", BOOL)]);
    for i in doc.root() {
        let Some((key, value)) = doc.key(i, 2) else {
            continue;
        };
        if !value.is_empty() || key.starts_with("m_") {
            continue;
        }
        let Some(scope) = doc.block(doc.root(), 2, key) else {
            continue;
        };
        if doc.value(scope.clone(), 4, "m_OverrideState").is_none() {
            continue;
        }
        edits.extend(doc.edit(
            scope.clone(),
            4,
            "m_OverrideState",
            &format!("{key}: override"),
            BOOL,
        ));
        let rule = if doc
            .value(scope.clone(), 4, "m_Value")
            .is_some_and(|s| s.starts_with('{'))
        {
            Rule::Tuple
        } else {
            NUMBER
        };
        edits.extend(doc.edit(scope, 4, "m_Value", key, rule));
    }
    Some(LookObject {
        name: name.into(),
        fields,
        edits,
    })
}

pub fn inspect(root: &Path, entry: &LookEntry) -> Result<LookDetails, String> {
    let source = read_bounded(&root_relative(root, &entry.relative_path)?)?;
    let mut summary = vec![
        ("Kind".into(), entry.kind.label().into()),
        ("Bytes".into(), source.len().to_string()),
    ];
    let asset_guids = guids(&source);
    let includes = if entry.kind == LookKind::Shader {
        shader_includes(&source)
    } else {
        Vec::new()
    };
    let parsed = docs(&source);
    let names = parsed
        .iter()
        .filter(|d| d.id == "1")
        .filter_map(|doc| Some((doc.file_id, doc.top("m_Name")?)))
        .collect::<HashMap<_, _>>();
    let objects = match entry.kind {
        LookKind::Vfx => {
            let emitters: Vec<_> = parsed
                .iter()
                .filter(|doc| doc.id == "198" && !doc.stripped)
                .map(|doc| {
                    vfx_object(
                        doc,
                        doc.object_id()
                            .and_then(|id| names.get(id).copied())
                            .unwrap_or("Particle system"),
                    )
                })
                .collect();
            summary.push(("Particle systems".into(), emitters.len().to_string()));
            let renderers = parsed
                .iter()
                .filter(|doc| doc.id == "199" && !doc.stripped)
                .count();
            let instances = parsed.iter().filter(|doc| doc.id == "1001").count();
            if instances > 0 {
                summary.push(("Nested prefab instances".into(), instances.to_string()));
            }
            summary.push(("Particle renderers".into(), renderers.to_string()));
            emitters
        }
        LookKind::Shader => {
            if let Some(name) = source.lines().find_map(|line| {
                line.trim_start()
                    .strip_prefix("Shader")?
                    .trim_start()
                    .strip_prefix('"')?
                    .split('"')
                    .next()
            }) {
                summary.push(("Shader name".into(), name.to_owned()));
            }
            if matches!(
                extension(&entry.relative_path).as_str(),
                "shadergraph" | "shadersubgraph"
            ) {
                summary.push((
                    "Editor".into(),
                    "Use Shader Graph in Unity for node editing.".into(),
                ));
            }
            Vec::new()
        }
        LookKind::Material => parsed
            .iter()
            .filter(|doc| doc.id == "21")
            .map(material_object)
            .collect(),
        LookKind::Scene => scene_objects(&parsed, &names),
        LookKind::LightingAsset => parsed.iter().filter_map(lighting_object).collect(),
    };
    Ok(LookDetails {
        summary,
        objects,
        asset_guids,
        includes,
        source: Some(source),
    })
}

pub fn rendered_source(details: &LookDetails) -> Result<String, String> {
    let source = details.source.as_ref().ok_or("No source available.")?;
    let mut edits = details
        .objects
        .iter()
        .flat_map(|object| &object.edits)
        .filter(|field| field.changed())
        .collect::<Vec<_>>();
    for field in &edits {
        if !field.valid() {
            return Err(format!("Invalid value: {}", field.label));
        }
        if source.get(field.span.clone()) != Some(field.original.as_str()) {
            return Err(
                "The source changed after the fields were read. Re-open before saving.".into(),
            );
        }
    }
    edits.sort_by_key(|field| field.span.start);
    let mut output = source.clone();
    let mut next = output.len();
    for edit in edits.into_iter().rev() {
        if edit.span.end > next {
            return Err("Overlapping field edits.".into());
        }
        output.replace_range(edit.span.clone(), &edit.value);
        next = edit.span.start;
    }
    Ok(output)
}

/// Write only a new file, never overwrite a source asset or an existing export.
/// Metadata is intentionally not exported; Unity must assign the new copy its own GUID.
pub fn export_copy(out: &Path, contents: &str) -> Result<(), String> {
    let mut out_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    if let Err(error) = out_file
        .write_all(contents.as_bytes())
        .and_then(|_| out_file.sync_all())
    {
        drop(out_file);
        let _ = fs::remove_file(out);
        return Err(format!("{}: {error}", out.display()));
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct LookReferences {
    pub resolved: Vec<(String, PathBuf)>,
    pub unresolved: Vec<String>,
    pub used_by: Vec<PathBuf>,
}

pub fn references(
    root: &Path,
    entry: &LookEntry,
    details: &LookDetails,
) -> Result<LookReferences, String> {
    let mut result = LookReferences::default();
    let canonical = root.canonicalize().map_err(|e| e.to_string())?;
    let paths = walk(root)?;
    let mut index = HashMap::new();
    let mut self_guid = None;
    for path in paths.iter().filter(|path| extension(path) == "meta") {
        let Ok(meta) = read_bounded(path) else {
            continue;
        };
        let Some(guid) = meta
            .lines()
            .find_map(|line| line.strip_prefix("guid: "))
            .map(str::trim)
            .filter(|guid| guid.len() == 32 && guid.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        let asset = path.with_extension("");
        let Ok(relative) = asset.strip_prefix(&canonical) else {
            continue;
        };
        if relative == entry.relative_path {
            self_guid = Some(guid.to_owned());
        }
        if asset.is_file() {
            index.insert(guid.to_ascii_lowercase(), relative.to_path_buf());
        }
    }
    for guid in &details.asset_guids {
        match index.get(guid) {
            Some(path) => result.resolved.push((guid.clone(), path.clone())),
            None => result.unresolved.push(guid.clone()),
        }
    }
    for path in paths.into_iter().filter(|path| {
        matches!(
            extension(path).as_str(),
            "unity"
                | "asset"
                | "prefab"
                | "mat"
                | "shader"
                | "shadergraph"
                | "shadersubgraph"
                | "hlsl"
                | "cginc"
                | "compute"
        )
    }) {
        let Ok(relative) = path.strip_prefix(&canonical) else {
            continue;
        };
        if relative == entry.relative_path {
            continue;
        }
        let Ok(source) = read_bounded(&path) else {
            continue;
        };
        let guid_match = self_guid.as_deref().is_some_and(|guid| {
            guids(&source)
                .iter()
                .any(|value| value.eq_ignore_ascii_case(guid))
        });
        let include_match = if matches!(entry.kind, LookKind::Shader) {
            shader_includes(&source).iter().any(|value| {
                let include = Path::new(value);
                let relative_name = path.parent().unwrap_or_else(|| Path::new("")).join(include);
                let project_name = canonical.join(include);
                [relative_name, project_name].into_iter().any(|candidate| {
                    candidate
                        .canonicalize()
                        .ok()
                        .is_some_and(|p| p == canonical.join(&entry.relative_path))
                })
            })
        } else {
            false
        };
        if guid_match || include_match {
            result.used_by.push(relative.to_path_buf());
        }
    }
    Ok(result)
}
