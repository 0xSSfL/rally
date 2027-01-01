//! Filesystem helpers shared by config, instruction and location code (`packages/util/src/fs-util.ts`).

use std::io;
use std::path::{Path, PathBuf};

/// `FSUtil.isAccessDenied`: a permission denial, including sandbox denials (`EACCES`, `EPERM`).
pub fn access_denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Delete a directory tree without following a symlink at `path`
/// itself: if `path` is a symlink (or a plain file), only the link/file
/// is removed and its target is untouched. A real directory is removed
/// recursively; nested symlinks inside it are unlinked, not followed,
/// by `remove_dir_all`. Missing paths report `NotFound`, exactly like
/// `remove_dir_all`, so callers keep their existing handling.
///
/// Bare `remove_dir_all` on a symlinked path is platform-dependent
/// (a Windows junction's contents can be deleted through the link);
/// checking `symlink_metadata` first makes the behaviour explicit and
/// portable. Same pattern as `rally-git`'s `remove_recursive`.
///
/// Limits: this guards `path` itself as observed at check time only.
/// It is not a race-proof guarantee — a path swapped between the
/// metadata check and the removal (TOCTOU), or a symlinked parent
/// component, is still resolved by the OS as usual.
pub fn remove_dir_all_guarded(path: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // Explicit first: a link is unlinked, never recursed into,
        // whatever it points at (including a directory or nothing).
        #[cfg(windows)]
        {
            // A directory symlink/junction cannot always be removed
            // with `remove_file`; `remove_dir` removes the link
            // itself, not its target's contents.
            return std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        }
        #[cfg(not(windows))]
        {
            return std::fs::remove_file(path);
        }
    }
    if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// `fs.realpath` / `fs.realpathSync.native`: the canonical absolute path with symlinks resolved.
///
/// On Windows `std::fs::canonicalize` returns a verbatim path (`\\?\C:\dir`, `\\?\UNC\server\share`), which Node
/// never hands out (libuv strips the prefix from `GetFinalPathNameByHandle`) and which breaks wherever the path is
/// shown, turned into a `file://` URL or given to another program (`git worktree add` cannot create `//?/C:/...`).
/// This returns the same path in its ordinary form (`C:\dir`, `\\server\share`); elsewhere it is
/// `std::fs::canonicalize`. Rust's own file APIs add the prefix back where a long path needs it.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(simplified)
}

/// `canonicalize` for async callers.
pub async fn canonicalize_async(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    tokio::fs::canonicalize(path).await.map(simplified)
}

/// A Windows verbatim path (`\\?\C:\dir`, `\\?\UNC\server\share\dir`) in its ordinary form, the way libuv returns
/// real paths; any other path unchanged.
pub fn simplified(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let Some(text) = path.to_str() else { return path };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[0].is_ascii_alphabetic() && rest.as_bytes()[1] == b':' => PathBuf::from(rest),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denial_kinds() {
        #[cfg(unix)]
        {
            assert!(access_denied(&io::Error::from_raw_os_error(13)));
            assert!(access_denied(&io::Error::from_raw_os_error(1)));
        }
        // ERROR_ACCESS_DENIED
        #[cfg(windows)]
        assert!(access_denied(&io::Error::from_raw_os_error(5)));
        assert!(!access_denied(&io::Error::from(io::ErrorKind::NotFound)));
    }

    #[test]
    fn guarded_delete_removes_real_tree_and_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("nested")).unwrap();
        std::fs::write(tree.join("nested/file.txt"), "x").unwrap();
        remove_dir_all_guarded(&tree).unwrap();
        assert!(!tree.exists());
        let missing = remove_dir_all_guarded(&dir.path().join("nope")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn guarded_delete_never_follows_symlink_to_external_dir() {
        let dir = tempfile::tempdir().unwrap();
        let external = dir.path().join("external");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("keep.txt"), "keep").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&external, &link).unwrap();

        remove_dir_all_guarded(&link).unwrap();

        assert!(!link.exists(), "the link itself is removed");
        assert_eq!(std::fs::read_to_string(external.join("keep.txt")).unwrap(), "keep", "target intact");
    }

    #[test]
    fn guarded_delete_removes_plain_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain.txt");
        std::fs::write(&file, "x").unwrap();
        remove_dir_all_guarded(&file).unwrap();
        assert!(!file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn guarded_delete_removes_broken_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("broken");
        std::os::unix::fs::symlink(dir.path().join("no-such-target"), &link).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_ok(), "link exists before");
        remove_dir_all_guarded(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err(), "the broken link itself is removed");
    }

    #[test]
    fn canonical_paths_are_not_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let real = canonicalize(dir.path()).unwrap();
        assert!(real.is_absolute());
        assert!(!real.to_string_lossy().starts_with(r"\\?\"), "{}", real.display());
        assert_eq!(canonicalize(real.join(".")).unwrap(), real);
        if cfg!(windows) {
            assert_eq!(simplified(PathBuf::from(r"\\?\C:\a\b")), PathBuf::from(r"C:\a\b"));
            assert_eq!(simplified(PathBuf::from(r"\\?\UNC\server\share\a")), PathBuf::from(r"\\server\share\a"));
            assert_eq!(simplified(PathBuf::from(r"\\?\Volume{x}\a")), PathBuf::from(r"\\?\Volume{x}\a"));
        }
        assert_eq!(simplified(PathBuf::from("/a/b")), PathBuf::from("/a/b"));
    }
}
