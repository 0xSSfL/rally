//! Sharing a project with another device through the relay.
//!
//! No SSH, no open port, no shared filesystem: files are sealed into encrypted
//! frames and pushed through the same relay the devices already use, so the
//! relay only ever sees ciphertext — exactly like tasks.
//!
//! The transfer is deliberately **one-way**. The sender streams the project and
//! does not wait for anything back:
//!
//! ```text
//! sender                    receiver (`rally serve`)
//!   sync.begin ───────────▶  creates <share-root>/<project>
//!   sync.chunk ───────────▶  writes each chunk at its offset
//!   sync.end   ───────────▶  (nothing to send back)
//! ```
//!
//! That matters because both ends poll the same per-device frame queue: if the
//! sender waited for an `accept` reply, a `rally serve` running on the sending
//! machine (the normal case — it is what keeps the machine online) would drain
//! that reply first and the sender would hang. Streaming one way means there is
//! nothing to lose. The receiver decides where files land (its own share
//! folder), so the sender never needs the remote home directory or user name.
//!
//! Chunks carry an explicit offset, so a receiver needs no per-transfer state:
//! it opens the file, seeks, writes. Files are written to `<name>.rally-part`
//! and renamed only when the last chunk arrives, so an interrupted transfer
//! never leaves a half-written file in place of a good one.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{AccountState, ConnectConfig};
use crate::protocol::{Device, Frame, now_ms};

/// Raw bytes per chunk. Base64 inflates this by ~4/3, and the relay keeps
/// frames in memory, so this stays well under a megabyte on the wire.
pub const CHUNK: usize = 64 * 1024;

/// Refuse anything absurd rather than filling the relay's memory.
pub const MAX_FILE: u64 = 512 * 1024 * 1024;

/// Directories that are never worth sending: large, machine-specific, and
/// rebuilt on demand.
pub const BUILD_EXCLUDES: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".gradle",
    ".cache",
];

/// A file-sharing message. Serialized to JSON, then encrypted into a
/// [`Frame`]'s ciphertext like a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SyncFrame {
    /// "A project called `project` is starting; `files` of them, `bytes` total."
    #[serde(rename = "sync.begin")]
    Begin { id: String, project: String, files: u32, bytes: u64 },
    /// A slice of one file, written at `offset`. `last` closes the file.
    #[serde(rename = "sync.chunk")]
    Chunk { id: String, path: String, offset: u64, data: String, last: bool },
    /// "That was all of it."
    #[serde(rename = "sync.end")]
    End { id: String },
}

impl SyncFrame {
    pub fn id(&self) -> &str {
        match self {
            SyncFrame::Begin { id, .. } | SyncFrame::Chunk { id, .. } | SyncFrame::End { id } => id,
        }
    }
}

/// What was sent, for the command's summary line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    /// The project name the receiver files it under.
    pub project: String,
    pub files: usize,
    pub bytes: u64,
}

/// One file to send, with its path relative to the project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
}

/// The files of `root`, following `.gitignore` and skipping build output.
///
/// `include_build` turns both filters off, for the rare case where the remote
/// machine cannot rebuild (no toolchain, no registry access).
pub fn collect(root: &Path, include_build: bool) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .standard_filters(!include_build)
        .hidden(false)
        .git_ignore(!include_build)
        .git_exclude(!include_build)
        .git_global(!include_build)
        // `.git` is never useful on the other side and can be large.
        .filter_entry(move |e| e.file_name() != ".git" && (include_build || !is_build_dir(e)));
    for entry in builder.build() {
        let entry = entry?;
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if size > MAX_FILE {
            anyhow::bail!("{} is larger than the {} MiB limit", entry.path().display(), MAX_FILE / 1024 / 1024);
        }
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        // A path that cannot be represented on the wire is skipped, not fatal.
        let Some(path) = relative.to_str().map(str::to_string) else { continue };
        if path.is_empty() {
            continue;
        }
        out.push(Entry { path, size });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn is_build_dir(entry: &ignore::DirEntry) -> bool {
    entry.file_type().is_some_and(|t| t.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| BUILD_EXCLUDES.contains(&name))
}

/// Join a received relative path onto `root`, refusing anything that could
/// escape it. A sender is another machine's process, so its paths are input
/// from outside: `..`, absolute paths and Windows prefixes are all rejected.
pub fn safe_join(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    if relative.is_empty() {
        anyhow::bail!("empty path");
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => anyhow::bail!("refusing a path with `..`: {relative}"),
            Component::RootDir | Component::Prefix(_) => anyhow::bail!("refusing an absolute path: {relative}"),
        }
    }
    Ok(root.join(path))
}

/// Send `local` to `target` (a device id or name) through the relay.
///
/// The receiving machine must be running `rally serve` (or `rally connect
/// poll`) so something is there to write the files.
pub async fn push(config: &ConnectConfig, target: &str, local: &Path, include_build: bool) -> Result<Sent> {
    let local = local.canonicalize().with_context(|| format!("reading {}", local.display()))?;
    if !local.is_dir() {
        anyhow::bail!("{} is not a directory", local.display());
    }

    // Resolve the recipient and the account group that can address it.
    let grouped = crate::multi::devices_by_account(config).await;
    let (group, recipient) = grouped
        .iter()
        .find_map(|(group, devices)| {
            devices
                .iter()
                .find(|d| d.id == target || d.name == target)
                .map(|d| (group.clone(), d.clone()))
        })
        .with_context(|| format!("device not found: {target}"))?;
    let sender: AccountState = config
        .accounts()
        .into_iter()
        .find(|a| a.account == group)
        .context("account group not found")?;
    let keypair = sender.keypair()?;

    let files = collect(&local, include_build)?;
    if files.is_empty() {
        anyhow::bail!(
            "nothing to send: {} has no files after filtering (build output and ignored files are skipped; try --include-build)",
            local.display()
        );
    }
    let bytes: u64 = files.iter().map(|f| f.size).sum();
    let project = local
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());
    let id = format!("sync-{}", now_ms());

    let send = |frame: SyncFrame| {
        let relay = config.relay.clone();
        let keypair = keypair.clone();
        let from = sender.device.id.clone();
        let to = recipient.clone();
        async move { send_frame(&relay, &keypair, &from, &to, &frame).await }
    };

    send(SyncFrame::Begin { id: id.clone(), project: project.clone(), files: files.len() as u32, bytes }).await?;

    for entry in &files {
        let full = local.join(&entry.path);
        let data = std::fs::read(&full).with_context(|| format!("reading {}", full.display()))?;
        let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[]] } else { data.chunks(CHUNK).collect() };
        let total = chunks.len();
        for (index, chunk) in chunks.iter().enumerate() {
            let frame = SyncFrame::Chunk {
                id: id.clone(),
                path: entry.path.clone(),
                offset: (index * CHUNK) as u64,
                data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, chunk),
                last: index + 1 == total,
            };
            send(frame).await?;
        }
    }

    send(SyncFrame::End { id }).await?;
    Ok(Sent { project, files: files.len(), bytes })
}

/// Seal `frame` to `to`'s public key and hand it to the relay.
async fn send_frame(
    relay: &str,
    keypair: &crate::crypto::Keypair,
    from: &str,
    to: &Device,
    frame: &SyncFrame,
) -> Result<()> {
    let plain = serde_json::to_vec(frame)?;
    let ciphertext = keypair.encrypt(&to.public_key, &plain)?;
    crate::client::send_frame(
        relay,
        &Frame { from: from.to_string(), to: to.id.clone(), ciphertext, id: String::new(), time: 0 },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_with_a_kind_tag() {
        let frame = SyncFrame::Chunk {
            id: "s1".into(),
            path: "src/main.rs".into(),
            offset: 64,
            data: "aGk=".into(),
            last: true,
        };
        let json = serde_json::to_value(&frame).unwrap();
        assert_eq!(json["kind"], "sync.chunk");
        let back: SyncFrame = serde_json::from_value(json).unwrap();
        assert_eq!(back, frame);
        assert_eq!(back.id(), "s1");
    }

    #[test]
    fn begin_and_end_carry_the_transfer_id() {
        let begin = SyncFrame::Begin { id: "s9".into(), project: "p".into(), files: 2, bytes: 9 };
        let end = SyncFrame::End { id: "s9".into() };
        assert_eq!(begin.id(), "s9");
        assert_eq!(end.id(), "s9");
        assert_eq!(serde_json::to_value(&end).unwrap()["kind"], "sync.end");
    }

    #[test]
    fn a_relative_path_stays_under_the_root() {
        let root = Path::new("/share/proj");
        assert_eq!(safe_join(root, "src/main.rs").unwrap(), root.join("src/main.rs"));
        assert_eq!(safe_join(root, "./a").unwrap(), root.join("a"));
    }

    #[test]
    fn traversal_is_refused() {
        let root = Path::new("/share/proj");
        assert!(safe_join(root, "../etc/passwd").is_err());
        assert!(safe_join(root, "src/../../x").is_err());
    }

    #[test]
    fn absolute_paths_are_refused() {
        assert!(safe_join(Path::new("/share/p"), "/etc/passwd").is_err());
        assert!(safe_join(Path::new("/share/p"), "").is_err());
    }

    #[test]
    fn collect_skips_build_output_and_git() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main(){}").unwrap();
        std::fs::write(root.join("node_modules/x/i.js"), "x").unwrap();
        std::fs::write(root.join(".git/config"), "x").unwrap();

        let files = collect(root, false).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["src/main.rs"], "{paths:?}");

        // With build output included, node_modules comes back but `.git` never does.
        let all = collect(root, true).unwrap();
        let paths: Vec<&str> = all.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"node_modules/x/i.js"), "{paths:?}");
        assert!(!paths.iter().any(|p| p.starts_with(".git/")), "{paths:?}");
    }

    #[test]
    fn collect_reports_sizes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let files = collect(dir.path(), false).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].size, 5);
    }
}
