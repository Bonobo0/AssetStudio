use crate::{files, looks};
use files::{Result, err, inside};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Kind {
    #[default]
    Vfx,
    Sfx,
    Bgm,
    Shader,
    Lighting,
    Ui,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Vfx,
        Self::Sfx,
        Self::Bgm,
        Self::Shader,
        Self::Lighting,
        Self::Ui,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vfx => "VFX",
            Self::Sfx => "SFX",
            Self::Bgm => "BGM",
            Self::Shader => "Shaders",
            Self::Lighting => "Lighting",
            Self::Ui => "UI Studio",
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(self, Self::Sfx | Self::Bgm)
    }

    pub fn ext(self) -> &'static [&'static str] {
        match self {
            Self::Vfx => &["prefab"],
            Self::Sfx | Self::Bgm => &["wav"],
            Self::Shader => &[
                "shader",
                "hlsl",
                "cginc",
                "compute",
                "mat",
                "shadergraph",
                "shadersubgraph",
                "raytrace",
                "glslinc",
            ],
            Self::Lighting => &["unity", "lighting", "lightingdata", "asset", "prefab"],
            Self::Ui => &["uxml", "uss"],
        }
    }

    pub fn import_folder(self) -> &'static str {
        match self {
            Self::Vfx => "VFX",
            Self::Sfx => "SFX",
            Self::Bgm => "Music",
            Self::Shader => "Shaders",
            Self::Lighting => "Lighting",
            Self::Ui => "UI",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Asset {
    pub path: String,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub subkind: String,
    pub ready: bool,
    pub bytes: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub workspace_copy: bool,
    pub provenance: &'static str,
}

impl Asset {
    pub fn full_path(&self, root: &Path) -> Result<PathBuf> {
        inside(root, &self.path)
    }

    pub fn kind_with(&self, labels: &Labels) -> Kind {
        if self.kind.is_audio() {
            if let Some(kind) = labels
                .get(&self.id)
                .and_then(|x| x.category)
                .filter(|x| x.is_audio())
            {
                return kind;
            }
        }
        self.kind
    }

    pub fn matches(&self, needles: &[String], labels: &Labels) -> bool {
        let value = format!(
            "{} {} {} {}",
            self.name,
            self.path,
            self.subkind,
            labels.get(&self.id).map(|t| t.tags.as_str()).unwrap_or("")
        )
        .to_lowercase();
        needles.iter().all(|token| value.contains(token))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub category: Option<Kind>,
}
pub type Labels = BTreeMap<String, Label>;

#[derive(Debug, Default, Serialize)]
pub struct Catalog {
    pub items: Vec<Asset>,
    pub missing_lfs: usize,
    #[serde(skip)]
    pub warnings: Vec<String>,
}

pub fn audio_kind(path: &str) -> Kind {
    let lower = path.to_lowercase();
    if lower
        .split(['/', '\\', '-', '.', ' ', '_'])
        .any(|s| ["bgm", "music", "soundtrack", "ost", "음악", "배경음악"].contains(&s))
    {
        Kind::Bgm
    } else {
        Kind::Sfx
    }
}

pub fn eligible_root(path: &Path) -> bool {
    path.join("Assets").is_dir() && path.join("ProjectSettings").is_dir()
}

pub fn find_root() -> Option<PathBuf> {
    [env::current_dir().ok(), env::current_exe().ok()]
        .into_iter()
        .flatten()
        .find_map(|p| {
            p.ancestors()
                .find(|candidate| eligible_root(candidate))
                .and_then(|p| p.canonicalize().ok())
        })
}

fn asset(root: &Path, path: String, kind: Kind, subkind: String) -> Result<Asset> {
    let full = inside(root, &path)?;
    let mut bytes = fs::metadata(&full).map_err(err)?.len();
    let mut subkind = subkind;
    let ready = match files::lfs_size(&full) {
        Some(size) => {
            bytes = size;
            subkind.push_str(" · Git LFS");
            false
        }
        None => true,
    };
    let id =
        files::guid_from_meta(&files::meta_path(&full)).unwrap_or_else(|| format!("path:{path}"));
    Ok(Asset {
        id,
        name: files::stem(&full),
        provenance: "로컬 원본",
        path,
        kind,
        subkind,
        ready,
        workspace_copy: false,
        bytes,
    })
}

pub fn scan(root: &Path) -> Result<Catalog> {
    if !eligible_root(root) {
        return Err("Assets와 ProjectSettings가 있는 Unity 프로젝트 루트를 선택하세요.".into());
    }
    let assets = inside(root, "Assets")?;
    let mut catalog = Catalog::default();
    // Parsing, not filename heuristics, distinguishes Unity VFX prefabs.
    for entry in looks::discover(root)? {
        let path = files::slash(&entry.relative_path);
        let (kind, subkind) = match entry.kind {
            looks::LookKind::Vfx => (Kind::Vfx, "ParticleSystem"),
            looks::LookKind::Shader => (Kind::Shader, "Shader source"),
            looks::LookKind::Material => (Kind::Shader, "Material"),
            looks::LookKind::Scene => (Kind::Lighting, "Scene"),
            looks::LookKind::LightingAsset => (Kind::Lighting, "Lighting asset"),
        };
        match asset(root, path.clone(), kind, subkind.into()) {
            Ok(row) => {
                catalog.items.push(row);
            }
            Err(e) => catalog.warnings.push(e),
        }
    }

    for absolute in files::entries(&assets) {
        let ext = files::extension(&absolute);
        if matches!(ext.as_str(), "uxml" | "uss") {
            if let Ok(relative) = absolute.strip_prefix(root) {
                match asset(
                    root,
                    files::slash(relative),
                    Kind::Ui,
                    ext.to_ascii_uppercase(),
                ) {
                    Ok(row) => catalog.items.push(row),
                    Err(error) => catalog.warnings.push(error),
                }
            }
            continue;
        }
        if ext != "wav" {
            if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "tga" | "dds" | "tiff" | "psd"
            ) && files::lfs_size(&absolute).is_some()
            {
                catalog.missing_lfs += 1;
            }
            continue;
        }
        let Ok(relative) = absolute.strip_prefix(root) else {
            continue;
        };
        let path = files::slash(relative);
        if let Ok(row) = asset(root, path.clone(), audio_kind(&path), "WAV".into()) {
            catalog.items.push(row);
        }
    }
    catalog.missing_lfs += catalog.items.iter().filter(|item| !item.ready).count();
    sort_items(&mut catalog.items);
    Ok(catalog)
}

pub fn sort_items(items: &mut [Asset]) {
    items.sort_by(|a, b| {
        b.ready
            .cmp(&a.ready)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.path.cmp(&b.path))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_categories_and_path_validation() {
        assert_eq!(audio_kind("Assets/Audio/Music/Boss.wav"), Kind::Bgm);
        assert_eq!(audio_kind("Assets/SFX/boom.wav"), Kind::Sfx);
        assert!(files::relative("Assets/Audio/SFX/../../other.wav").is_err());
    }
}
