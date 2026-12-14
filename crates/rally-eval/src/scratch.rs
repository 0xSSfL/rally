//! Scratch directories, fixture copying and content hashing.
//!
//! Every run gets its own directory under the system temporary directory
//! (`TMPDIR` when set). Nothing is written outside it and rally's own data
//! directories are never touched.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary directory removed on drop unless it is kept.
pub struct ScratchDir {
    path: PathBuf,
    keep: bool,
}

impl ScratchDir {
    pub fn create(prefix: &str) -> std::io::Result<Self> {
        let base = std::env::temp_dir();
        std::fs::create_dir_all(&base)?;
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = base.join(format!("{prefix}-{}-{n}", std::process::id()));
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        std::fs::create_dir_all(&path)?;
        Ok(Self { path, keep: false })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Keep the directory after drop (for debugging a failed run).
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Recursively copy `src` into `dst`. Symlinks are refused rather than followed:
/// a fixture with a link could escape the scratch directory.
pub fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    let mut entries: Vec<_> = std::fs::read_dir(src)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&from, &to)?;
        } else {
            return Err(std::io::Error::other(format!(
                "refusing to copy non-regular file {}",
                from.display()
            )));
        }
    }
    Ok(())
}

/// Every regular file under `root`, as sorted relative paths.
pub fn list_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let ty = entry.file_type()?;
            if ty.is_dir() {
                walk(root, &path, out)?;
            } else if ty.is_file() {
                out.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = vec![];
    walk(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

/// SHA-256 of a file's bytes, lowercase hex.
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 over the sorted `(relative path, bytes)` pairs of a directory.
/// Changing a file, adding one or renaming one all change the digest.
pub fn hash_dir(root: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    for rel in list_files(root)? {
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update([0u8]);
        hasher.update(std::fs::read(root.join(&rel))?);
        hasher.update([0u8]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(value)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_change_with_content_and_names() {
        let dir = ScratchDir::create("rally-eval-hash").unwrap();
        let a = dir.path().join("a");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("one.txt"), "one").unwrap();
        let first = hash_dir(&a).unwrap();
        std::fs::write(a.join("two.txt"), "two").unwrap();
        let second = hash_dir(&a).unwrap();
        assert_ne!(first, second, "adding a file must change the digest");
        std::fs::write(a.join("one.txt"), "ONE").unwrap();
        assert_ne!(
            second,
            hash_dir(&a).unwrap(),
            "editing a file must change the digest"
        );
        assert_eq!(
            list_files(&a).unwrap(),
            vec![PathBuf::from("one.txt"), PathBuf::from("two.txt")]
        );
    }
}
