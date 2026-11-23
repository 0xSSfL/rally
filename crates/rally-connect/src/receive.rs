//! Accepting files pushed through the relay.
//!
//! The other half of [`crate::sync`]: a machine running `rally serve` (or
//! `rally connect poll`) drains its frames and writes incoming projects under
//! its share root. Nothing is sent back — see [`crate::sync`] for why the
//! transfer is one-way.
//!
//! Nothing here trusts the sender. Paths are joined through
//! [`crate::sync::safe_join`], so a compromised or buggy peer cannot write
//! outside the share root, and each file is written as `<name>.rally-part`
//! until its last chunk arrives.

use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::config::{AccountState, ConnectConfig};
use crate::protocol::{Device, Frame};
use crate::sync::{SyncFrame, safe_join};

/// Accepts transfers for as long as it lives.
pub struct Receiver {
    /// Where projects land, e.g. `<data>/share`.
    share_root: PathBuf,
    /// Transfer id → the folder it writes into. Populated by `Begin`, cleared
    /// by `End`, so a chunk for an unknown id cannot create files.
    open: HashMap<String, PathBuf>,
}

impl Receiver {
    pub fn new(share_root: impl Into<PathBuf>) -> Self {
        Receiver { share_root: share_root.into(), open: HashMap::new() }
    }

    pub fn share_root(&self) -> &Path {
        &self.share_root
    }

    /// Handle one decrypted frame. Returns the project folder when a transfer
    /// finishes, so a caller can log where it landed.
    pub fn handle(&mut self, frame: SyncFrame) -> Result<Option<PathBuf>> {
        match frame {
            SyncFrame::Begin { id, project, .. } => {
                std::fs::create_dir_all(&self.share_root)?;
                let root = project_root(&self.share_root, &project);
                std::fs::create_dir_all(&root)?;
                self.open.insert(id, root);
                Ok(None)
            }
            SyncFrame::Chunk { id, path, offset, data, last } => {
                let Some(root) = self.open.get(&id).cloned() else {
                    // A chunk for a transfer we never started: ignore it rather
                    // than creating files for an unknown id.
                    return Ok(None);
                };
                let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &data)?;
                let target = safe_join(&root, &path)?;
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                // `safe_join` rejects `..` and absolute paths lexically, but a
                // symlink already inside the share root would still redirect the
                // write elsewhere. Resolve the parent and confirm it is really
                // inside the root before touching the file.
                ensure_inside(&self.share_root, &root, target.parent())?;
                // Written aside until the file is whole, so an interrupted
                // transfer cannot replace a good file with a truncated one.
                let part = part_path(&target);
                let mut file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&part)?;
                file.seek(SeekFrom::Start(offset))?;
                file.write_all(&bytes)?;
                if last {
                    drop(file);
                    std::fs::rename(&part, &target)?;
                }
                Ok(None)
            }
            SyncFrame::End { id } => Ok(self.open.remove(&id)),
        }
    }
}

/// Confirm that `dir` (and `root`) really resolve inside `share_root`.
///
/// `safe_join` is lexical, so a symlink planted in the share root would still
/// let a write escape it. Canonicalizing catches that: after following links,
/// the parent must still start with the share root.
fn ensure_inside(share_root: &Path, root: &Path, dir: Option<&Path>) -> Result<()> {
    let share = share_root.canonicalize()?;
    for path in [Some(root), dir].into_iter().flatten() {
        // The directory may not exist yet for the first file of a transfer;
        // only an existing path can be a symlink, so skip those.
        let Ok(real) = path.canonicalize() else { continue };
        if !real.starts_with(&share) {
            anyhow::bail!("refusing to write outside the share root: {}", real.display());
        }
    }
    Ok(())
}

/// `<name>.rally-part` — the temporary name a file carries until it is whole.
fn part_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    name.push_str(".rally-part");
    target.with_file_name(name)
}

/// The folder a project lands in.
///
/// A project keeps its folder across transfers, so the workflow "edit here,
/// share again, run there" updates the same tree instead of piling up
/// `proj`, `proj-1`, `proj-2`. Nothing is deleted, though: files that no
/// longer exist locally stay behind, like a plain `rsync` without `--delete`.
///
/// The name comes from the other machine, so only its leaf is kept: `../../etc`
/// becomes `<share>/etc`, never a path outside the share root.
fn project_root(share_root: &Path, project: &str) -> PathBuf {
    let leaf = Path::new(project)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty() && n != "." && n != "..")
        .unwrap_or_else(|| "project".into());
    share_root.join(leaf)
}

/// Drain this device's frames once, accepting any transfers addressed to it.
///
/// Returns how many frames were handled, so a caller can tell an idle poll
/// from a busy one.
pub async fn poll_once(config: &ConnectConfig, receiver: &mut Receiver) -> Result<usize> {
    let mut handled = 0;
    // Sender public keys come from the relay's device list, not the frame: a
    // frame only names ids, and anyone could claim one. Fetched at most once
    // per poll, and only if something is waiting.
    let mut devices: Option<Vec<Device>> = None;
    for account in config.accounts() {
        let frames = match crate::client::poll_frames(&config.relay, &account.token, &account.device.id).await {
            Ok(frames) => frames,
            // One unreachable group must not stop the others.
            Err(_) => continue,
        };
        if frames.is_empty() {
            continue;
        }
        if devices.is_none() {
            devices = crate::multi::all_devices(config).await.ok();
        }
        let Some(devices) = devices.as_deref() else { continue };
        for frame in frames {
            if let Some(n) = handle_frame(&account, devices, &frame, receiver).await {
                handled += n;
            }
        }
    }
    Ok(handled)
}

/// Decrypt one frame and let the receiver act on it. `None` means it was not a
/// sync frame (a task, or something we cannot read).
async fn handle_frame(
    account: &AccountState,
    devices: &[Device],
    frame: &Frame,
    receiver: &mut Receiver,
) -> Option<usize> {
    let sender = devices.iter().find(|d| d.id == frame.from)?;
    let keypair = account.keypair().ok()?;
    let plain = keypair.decrypt(&sender.public_key, &frame.ciphertext).ok()?;
    let Ok(sync) = serde_json::from_slice::<SyncFrame>(&plain) else { return None };
    let finished = receiver.handle(sync).ok()?;
    if let Some(root) = finished {
        tracing::info!(path = %root.display(), from = %sender.name, "received a shared project");
    }
    Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin(id: &str, project: &str) -> SyncFrame {
        SyncFrame::Begin { id: id.into(), project: project.into(), files: 1, bytes: 10 }
    }

    fn chunk(id: &str, path: &str, offset: u64, data: &[u8], last: bool) -> SyncFrame {
        SyncFrame::Chunk {
            id: id.into(),
            path: path.into(),
            offset,
            data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data),
            last,
        }
    }

    #[test]
    fn a_transfer_writes_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s1", "proj")).unwrap();
        assert!(rx.handle(chunk("s1", "src/a.txt", 0, b"hello ", false)).unwrap().is_none());
        rx.handle(chunk("s1", "src/a.txt", 6, b"world", true)).unwrap();
        let done = rx.handle(SyncFrame::End { id: "s1".into() }).unwrap();

        let root = done.expect("end reports the folder");
        assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "hello world");
        // No partial file is left behind.
        assert!(!root.join("src/a.txt.rally-part").exists());
    }

    #[test]
    fn a_chunk_for_an_unknown_transfer_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        assert!(rx.handle(chunk("nope", "x", 0, b"data", true)).unwrap().is_none());
        assert!(!dir.path().join("x").exists());
        assert!(!dir.path().join("nope").exists());
    }

    #[test]
    fn a_traversal_attempt_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s1", "proj")).unwrap();
        assert!(rx.handle(chunk("s1", "../../escape", 0, b"x", true)).is_err());
    }

    #[test]
    fn an_empty_file_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s1", "proj")).unwrap();
        rx.handle(chunk("s1", "empty", 0, b"", true)).unwrap();
        let root = rx.handle(SyncFrame::End { id: "s1".into() }).unwrap().unwrap();
        assert_eq!(std::fs::metadata(root.join("empty")).unwrap().len(), 0);
    }

    #[test]
    fn resending_a_project_reuses_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s1", "proj")).unwrap();
        rx.handle(chunk("s1", "a", 0, b"one", true)).unwrap();
        let first = rx.handle(SyncFrame::End { id: "s1".into() }).unwrap().unwrap();
        // Sending again (a new transfer id) must land in the same tree.
        rx.handle(begin("s2", "proj")).unwrap();
        rx.handle(chunk("s2", "b", 0, b"two", true)).unwrap();
        let second = rx.handle(SyncFrame::End { id: "s2".into() }).unwrap().unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read_to_string(first.join("a")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(first.join("b")).unwrap(), "two");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_the_share_root_cannot_redirect_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s1", "proj")).unwrap();
        let root = dir.path().join("proj");
        // A peer-planted link: proj/evil -> outside.
        std::os::unix::fs::symlink(outside.path(), root.join("evil")).unwrap();
        assert!(rx.handle(chunk("s1", "evil/pwned", 0, b"x", true)).is_err());
        assert!(!outside.path().join("pwned").exists());
    }

    #[test]
    fn a_project_name_cannot_escape_the_share_root() {
        let dir = tempfile::tempdir().unwrap();
        let mut rx = Receiver::new(dir.path());
        rx.handle(begin("s", "../../etc")).unwrap();
        let root = rx.handle(SyncFrame::End { id: "s".into() }).unwrap().unwrap();
        assert!(root.starts_with(dir.path()), "{0} escaped {1}", root.display(), dir.path().display());
        assert!(root.ends_with("etc"), "{}", root.display());
    }
}
