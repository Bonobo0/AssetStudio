use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    env, fs,
    io::{self, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
};
use walkdir::WalkDir;

pub type Result<T> = std::result::Result<T, String>;
pub const META_LIMIT: u64 = 8 * 1024 * 1024;
pub const YAML_LIMIT: u64 = 48 * 1024 * 1024;

pub fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub fn entries(root: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || (!e.file_type().is_symlink()
                    && !e.file_name().to_string_lossy().starts_with('.'))
        })
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
}

pub fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Asset".into())
}

pub fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take(max + 1).read_to_end(&mut buf).map_err(err)?;
    if buf.len() as u64 > max {
        return Err(format!("File limit exceeded: {}", path.display()));
    }
    Ok(buf)
}

pub fn read_text(path: &Path, max: u64) -> Result<String> {
    String::from_utf8(read(path, max)?).map_err(|e| format!("Not UTF-8, {}: {e}", path.display()))
}

pub fn relative(text: &str) -> Result<PathBuf> {
    let invalid = |s: &str| {
        s.is_empty()
            || s == "."
            || s == ".."
            || s.chars().any(|c| c == '\\' || c == ':' || c.is_control())
    };
    if text.len() > 1024 || text.split('/').any(invalid) {
        return Err(format!("Unsafe relative path: {text}"));
    }
    let path = PathBuf::from(text);
    if !path.components().all(|x| matches!(x, Component::Normal(_))) {
        return Err(format!("Unsafe relative path: {text}"));
    }
    Ok(path)
}

// Never follow symlink or junction components in project-owned paths. For
// missing descendants, the caller may create directories only after this check.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = relative(rel)?;
    if !root.is_dir() {
        return Err(format!("Workspace unavailable: {}", root.display()));
    }
    let root = root.canonicalize().map_err(err)?;
    let mut current = root.clone();
    for part in &rel {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink()
                    || !current.canonicalize().map_err(err)?.starts_with(&root)
                {
                    return Err(format!("Path escapes workspace: {}", current.display()));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(err(e)),
        }
    }
    Ok(current)
}

/// Identify pointer stubs without loading large binary assets.
pub fn lfs_size(path: &Path) -> Option<u64> {
    if fs::metadata(path).ok()?.len() > 1024 {
        return None;
    }
    let data = read_text(path, 1024).ok()?;
    let mut lines = data.lines();
    if lines.next()? != "version https://git-lfs.github.com/spec/v1" {
        return None;
    }
    let oid = lines
        .find(|line| line.starts_with("oid sha256:"))?
        .strip_prefix("oid sha256:")?;
    if oid.len() != 64 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    lines.find_map(|line| line.strip_prefix("size ")?.parse().ok())
}
pub fn hash(path: &Path, limit: u64) -> Result<(String, u64)> {
    let file = fs::File::open(path).map_err(err)?;
    let mut reader = BufReader::new(file).take(limit + 1);
    let mut hasher = Sha256::new();
    let bytes = io::copy(&mut reader, &mut hasher).map_err(err)?;
    if bytes > limit {
        return Err(format!("Large file exceeds limit: {}", path.display()));
    }
    Ok((format!("{:x}", hasher.finalize()), bytes))
}

pub fn meta_path(path: &Path) -> PathBuf {
    let mut result = path.as_os_str().to_owned();
    result.push(".meta");
    PathBuf::from(result)
}

pub fn guid_from_meta(path: &Path) -> Option<String> {
    let text = read_text(path, META_LIMIT).ok()?;
    let id = text
        .lines()
        .find_map(|line| line.strip_prefix("guid: "))?
        .trim();
    is_guid(id).then(|| id.to_ascii_lowercase())
}

pub fn is_guid(text: &str) -> bool {
    text.len() == 32 && text.as_bytes().iter().all(u8::is_ascii_hexdigit)
}

pub fn guid_refs(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("guid:").filter_map(|(i, _)| {
        let value = text.get(i + 5..)?.trim_start().get(..32)?;
        is_guid(value).then(|| value.to_ascii_lowercase())
    })
}

pub fn write_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().ok_or("Configuration path has no parent")?;
    fs::create_dir_all(parent).map_err(err)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(err)?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), value).map_err(err)?;
    tmp.as_file_mut().write_all(b"\n").map_err(err)?;
    tmp.persist(path).map_err(err)?;
    Ok(())
}

pub fn write_new<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().ok_or("Export path has no parent")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(err)?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), value).map_err(err)?;
    tmp.as_file_mut().write_all(b"\n").map_err(err)?;
    tmp.persist_noclobber(path).map_err(err)?;
    Ok(())
}

pub fn copy_new(source: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().ok_or("Destination has no parent")?;
    fs::create_dir_all(parent).map_err(err)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(err)?;
    let mut source = fs::File::open(source).map_err(err)?;
    io::copy(&mut source, tmp.as_file_mut()).map_err(err)?;
    tmp.persist_noclobber(target)
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(())
}

pub struct CopyPlan {
    items: Vec<(PathBuf, PathBuf, String, u64)>,
    seen: HashSet<PathBuf>,
}

impl CopyPlan {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub fn add(
        &mut self,
        source: PathBuf,
        target: PathBuf,
        expected: Option<(&str, u64)>,
        limit: u64,
    ) -> Result<()> {
        if !self.seen.insert(target.clone()) {
            return Err(format!("Duplicate destination: {}", target.display()));
        }
        let (checksum, bytes) = hash(&source, limit)?;
        if let Some((expected_hash, expected_size)) = expected {
            if expected_hash != checksum || bytes != expected_size {
                return Err(format!("SHA-256 or size mismatch: {}", source.display()));
            }
        }
        if target.exists() {
            if hash(&target, limit)? == (checksum.clone(), bytes) {
                return Ok(());
            }
            return Err(format!(
                "Refusing to overwrite a different file: {}",
                target.display()
            ));
        }
        self.items.push((source, target, checksum, bytes));
        Ok(())
    }

    pub fn execute(self) -> Result<usize> {
        let temp = tempfile::tempdir().map_err(err)?;
        let mut prepared = Vec::with_capacity(self.items.len());
        for (i, (source, target, checksum, bytes)) in self.items.into_iter().enumerate() {
            let stage = temp.path().join(i.to_string());
            fs::copy(&source, &stage).map_err(err)?;
            if hash(&stage, bytes)? != (checksum, bytes) {
                return Err(format!("File changed during copy: {}", source.display()));
            }
            prepared.push((stage, target));
        }
        let mut done = Vec::with_capacity(prepared.len());
        for (source, target) in prepared {
            if let Err(e) = copy_new(&source, &target) {
                for created in done.iter().rev() {
                    let _ = fs::remove_file(created);
                }
                return Err(e);
            }
            done.push(target);
        }
        Ok(done.len())
    }
}

pub fn canonical_destination(path: &Path) -> Result<PathBuf> {
    // Resolve existing parents, including symlinks, even when the final path does not exist.
    let mut current = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        match fs::symlink_metadata(&current) {
            Ok(_) => {
                let mut resolved = current.canonicalize().map_err(err)?;
                resolved.extend(missing.iter().rev());
                return Ok(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing.push(current.file_name().ok_or_else(|| err(e))?.to_owned());
                if !current.pop() || current.as_os_str().is_empty() {
                    current = std::env::current_dir().map_err(err)?;
                }
            }
            Err(e) => return Err(err(e)),
        }
    }
}

pub fn outside_sources(path: &Path, protected: &[PathBuf]) -> Result<()> {
    if !protected.is_empty() {
        let resolved = canonical_destination(path)?;
        if protected.iter().any(|root| resolved.starts_with(root)) {
            return Err(
                "연결된 원본 프로젝트 안에는 저장할 수 없습니다. 다른 폴더를 선택하세요.".into(),
            );
        }
    }
    Ok(())
}

pub fn local_config() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home).join("Library/Application Support/Bonobo0/MediaStudio");
    }
    #[cfg(target_os = "windows")]
    if let Some(home) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(home).join("Bonobo0/MediaStudio");
    }
    if let Some(home) = env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(home).join("bonobo-media-studio");
    }
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home).join(".config/bonobo-media-studio");
    }
    env::temp_dir().join("bonobo-media-studio-config")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escape_and_validates_copy() {
        let dir = tempfile::tempdir().unwrap();
        for value in [
            "",
            "../foo",
            "Assets/../foo",
            "Assets//file",
            "/Assets/x",
            "C:/Unity",
            "Assets\\x",
        ] {
            assert!(inside(dir.path(), value).is_err(), "{value}");
        }
        let src = inside(dir.path(), "source").unwrap();
        let dest = inside(dir.path(), "Assets/expected.txt").unwrap();
        fs::write(&src, b"abc").unwrap();
        let fingerprint = hash(&src, 3).unwrap();
        let mut plan = CopyPlan::new();
        plan.add(src.clone(), dest.clone(), Some((&fingerprint.0, 3)), 3)
            .unwrap();
        fs::write(&src, b"bad").unwrap();
        assert!(plan.execute().is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn create_new_never_clobbers() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::write(&first, b"original").unwrap();
        fs::write(&second, b"changed").unwrap();
        assert!(copy_new(&second, &first).is_err());
        assert_eq!(fs::read(&first).unwrap(), b"original");
    }
}
