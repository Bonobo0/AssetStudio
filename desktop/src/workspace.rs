use crate::{
    catalog,
    files::{self, Result},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn name(root: &Path) -> String {
    // Standard checkouts: read only the local origin stanza, never URLs in UI or logs.
    // If metadata isn't stored in this root (e.g. a linked worktree), use the folder name.
    files::inside(root, ".git/config")
        .ok()
        .and_then(|path| files::read_text(&path, 128 * 1024).ok())
        .and_then(|text| origin_name(&text))
        .or_else(|| {
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "Unity 프로젝트".into())
}

fn origin_name(config: &str) -> Option<String> {
    let mut origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            origin = line == r#"[remote "origin"]"#;
        } else if origin {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if !key.trim().eq_ignore_ascii_case("url") {
                continue;
            }
            let url = value.trim().trim_matches('"').trim_end_matches('/');
            let path = match url.split_once("://") {
                Some((_, rest)) => rest.split_once('/')?.1,
                None if url.contains(':') && !url.contains('\\') => url.split_once(':')?.1,
                None => url,
            };
            let filename = path.rsplit(['/', '\\']).next()?;
            let repo = filename.strip_suffix(".git").unwrap_or(filename);
            if repo.is_empty()
                || repo.starts_with('.')
                || repo
                    .chars()
                    .any(|c| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.'))
            {
                return None;
            }
            return Some(repo.chars().take(90).collect());
        }
    }
    None
}

pub fn copies(root: &Path, config: &Path) -> Result<PathBuf> {
    let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    // Reject overlap before creating any directories, even with a custom config path.
    let base = files::canonical_destination(config)?;
    if base.starts_with(root) {
        return Err("앱 설정 폴더가 원본 프로젝트 안에 있습니다. 외부 경로로 설정하세요.".into());
    }
    fs::create_dir_all(config).map_err(files::err)?;
    let folder = files::inside(config, &format!("projects/{key}"))?;
    for leaf in ["Assets", "ProjectSettings", "Exports"] {
        fs::create_dir_all(files::inside(config, &format!("projects/{key}/{leaf}"))?)
            .map_err(files::err)?;
    }
    Ok(folder)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    bytes: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stamp(std::sync::Arc<BTreeMap<PathBuf, Fingerprint>>);

impl Stamp {
    pub fn read(root: &Path) -> Result<Self> {
        let base = files::inside(root, "Assets")?;
        if !base.is_dir() {
            return Err(format!(
                "Assets 폴더에 접근할 수 없습니다: {}",
                root.display()
            ));
        }
        let mut files = BTreeMap::new();
        for item in walkdir::WalkDir::new(&base)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.file_type().is_symlink()
                        && !e.file_name().to_string_lossy().starts_with('.'))
            })
        {
            let item = item.map_err(files::err)?;
            if !item.file_type().is_file() {
                continue;
            }
            let meta = item.metadata().map_err(files::err)?;
            #[cfg(unix)]
            use std::os::unix::fs::MetadataExt;
            files.insert(
                item.path()
                    .strip_prefix(root)
                    .map_err(files::err)?
                    .to_owned(),
                Fingerprint {
                    bytes: meta.len(),
                    modified: meta.modified().ok(),
                    #[cfg(unix)]
                    identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
                },
            );
        }
        Ok(Self(files.into()))
    }

    pub fn changed(&self, other: &Self, path: &Path) -> bool {
        self.0.get(path) != other.0.get(path)
    }

    pub fn visual_dependencies_changed(&self, other: &Self) -> bool {
        let relevant = |p: &Path| {
            !p.file_name().is_some_and(|n| {
                n.to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".wav.meta")
            }) && !matches!(
                files::extension(p).as_str(),
                "wav" | "mp3" | "aiff" | "ogg" | "cs" | "md"
            )
        };
        self.0
            .keys()
            .chain(other.0.keys())
            .any(|p| relevant(p) && self.changed(other, p))
    }
}

pub fn scan(root: &Path, copies: Option<&Path>) -> Result<catalog::Catalog> {
    let mut result = catalog::scan(root)?;
    if let Some(copies) = copies {
        let mut local = catalog::scan(copies)?;
        for entry in &mut local.items {
            entry.workspace_copy = true;
            entry.id = format!("copy:{}", entry.id);
            entry.provenance = "작업 사본";
        }
        result.items.extend(local.items);
        result.warnings.extend(local.warnings);
        result.missing_lfs += local.missing_lfs;
        catalog::sort_items(&mut result.items);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_only_show_repository_leaf_not_remote_credentials() {
        let https = "[remote \"origin\"]\n url = https://token@example.test/team/Project.I.git";
        let ssh = "[remote \"origin\"]\n url = git@example.test:group/Project-I.git";
        assert_eq!(origin_name(https).as_deref(), Some("Project.I"));
        assert_eq!(origin_name(ssh).as_deref(), Some("Project-I"));
        assert_eq!(
            origin_name("[remote \"upstream\"]\n url = git@example.test:Project-I.git"),
            None
        );
        assert_eq!(
            origin_name("[remote \"origin\"]\n url = https://user:secret@example.test"),
            None
        );
    }

    #[test]
    fn separates_same_named_projects_and_protects_source() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().canonicalize().unwrap().join("team1/Game");
        let second = temp.path().canonicalize().unwrap().join("team2/Game");
        let config = temp.path().join("config");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        assert_ne!(
            copies(&first, &config).unwrap(),
            copies(&second, &config).unwrap()
        );
        assert!(copies(&first, &first.join("app-config")).is_err());
        assert!(!first.join("app-config").exists());
        assert!(files::outside_sources(&first.join("Assets/New.wav"), &[first.clone()]).is_err());
        assert!(files::outside_sources(&second.join("Assets/New.wav"), &[first.clone()]).is_ok());
        #[cfg(unix)]
        {
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(&first, &link).unwrap();
            assert!(files::outside_sources(&link.join("new.wav"), &[first]).is_err());
        }
    }

    #[test]
    fn detects_add_replace_rename_delete_and_ignores_library() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("Library")).unwrap();
        let empty = Stamp::read(&root).unwrap();
        fs::write(root.join("Library/test"), "ignored").unwrap();
        assert_eq!(empty, Stamp::read(&root).unwrap());
        let a = Path::new("Assets/a.prefab");
        let b = Path::new("Assets/b.prefab");
        fs::write(root.join(a), "a").unwrap();
        let added = Stamp::read(&root).unwrap();
        assert!(added.changed(&empty, a));
        let staged = tempfile::NamedTempFile::new_in(root.join("Assets")).unwrap();
        fs::write(staged.path(), "z").unwrap();
        staged.persist(root.join(a)).unwrap();
        let replaced = Stamp::read(&root).unwrap();
        assert!(replaced.changed(&added, a));
        fs::rename(root.join(a), root.join(b)).unwrap();
        let renamed = Stamp::read(&root).unwrap();
        assert!(renamed.changed(&replaced, a) && renamed.changed(&replaced, b));
        fs::remove_file(root.join(b)).unwrap();
        assert_eq!(empty, Stamp::read(&root).unwrap());
    }
}
