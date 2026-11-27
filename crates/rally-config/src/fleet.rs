//! The `fleet` trust block, edited without hand-writing JSON (`rally connect config`).
//!
//! `rally serve` answers a driver's `chat.turn` from this block: `serve::turn_policy` loads the
//! global config directory and asks [`crate::fold::fleet`]. The block has two independent fields,
//! and the difference between the last two states below is deliberate:
//!
//! - `accept_turn_config` off: nothing is accepted, whatever the list says.
//! - `trusted_devices` unset: every device in this account's relay group.
//! - `trusted_devices: []`: nobody. An empty list matches no device id, so it must never be read
//!   as "no restriction".
//!
//! Everything here writes only rally's own file ([`crate::discovery::WRITE_NAME`], or the
//! `rally.jsonc` that outranks it), keeps every other key and comment in the document, and proves
//! the result through the real load path (`parse_info`, i.e. `normalize`) before it lands: a
//! `fleet` block that the whitelist dropped would be written and then silently ignored.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::discovery::WRITE_NAME;
use crate::fold;
use crate::jsonc_edit::{self, ModifyOptions, Segment};
use crate::load::{load_directory, parse_info};

/// What the two fields say together. `Off` wins over the list: a machine that does not accept a
/// driver's credential accepts none, however its list reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustState {
    /// `accept_turn_config` is off (or unset).
    Off,
    /// Accepted, and `trusted_devices` is unset: the account's relay group is the boundary.
    GroupWide,
    /// Accepted, and `trusted_devices` is an explicit empty list: no device matches.
    Nobody,
    /// Accepted, and only these device ids may send a credential.
    Devices(Vec<String>),
}

/// This machine's effective trust state, read through the real load path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trust {
    pub accept: bool,
    /// As written: `None` is unset (the relay group), `Some([])` is trust nobody.
    pub trusted: Option<Vec<String>>,
    /// The file `grant`/`revoke` would edit.
    pub file: PathBuf,
}

impl Trust {
    pub fn state(&self) -> TrustState {
        if !self.accept {
            return TrustState::Off;
        }
        match &self.trusted {
            None => TrustState::GroupWide,
            Some(ids) if ids.is_empty() => TrustState::Nobody,
            Some(ids) => TrustState::Devices(ids.clone()),
        }
    }
}

/// What a `grant` changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted {
    /// The id was not in the list and was added.
    pub added: bool,
    /// `accept_turn_config` was off and is now on.
    pub enabled: bool,
    /// The list was unset (the whole relay group) and is now an explicit list of one. Worth
    /// saying out loud: that narrows who may drive a chat here.
    pub narrowed: bool,
}

/// What a `revoke` changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// The id was removed; `remaining` ids are left (`0` means trust nobody).
    Removed { remaining: usize },
    /// The id was not in the explicit list, so nothing changed.
    NotListed,
}

#[derive(Debug, thiserror::Error)]
pub enum TrustError {
    #[error("a device id is required")]
    EmptyDevice,
    #[error("{} is not a JSON or JSONC document; fix it by hand first", .0.display())]
    InvalidFile(PathBuf),
    #[error("could not edit {}: {cause}", file.display())]
    Edit { file: PathBuf, cause: String },
    #[error("refusing to write {}: {}", .0.display(), .1)]
    WouldNotLoad(PathBuf, String),
    #[error(
        "`trusted_devices` is unset in {}, so every device in this account's relay group is already trusted. An explicit list is the only way to exclude one device: `rally connect config grant <device>` starts one.",
        .0.display()
    )]
    GroupWide(PathBuf),
    #[error("could not read or write {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// The file this machine's fleet edits belong in: `rally.jsonc` when it exists (it outranks
/// `rally.json` in the load order, so it is the file whose `fleet` wins), otherwise `rally.json`.
/// Both are rally's own files; the `opencode.json[c]` fallbacks are never written.
pub fn write_target(dir: &Path) -> PathBuf {
    let jsonc = dir.join("rally.jsonc");
    if jsonc.is_file() { jsonc } else { dir.join(WRITE_NAME) }
}

/// Read the effective state. A directory that cannot be read is treated as "no policy", which is
/// exactly what `rally serve` does at startup, so `list` never claims more than the server honours.
pub fn read(dir: &Path) -> Trust {
    let entries = load_directory(dir).unwrap_or_default();
    let (accept, trusted) = fold::fleet(&entries);
    Trust { accept, trusted, file: write_target(dir) }
}

/// Trust `device` and turn acceptance on.
///
/// Acceptance is switched on rather than refused: `grant` while the feature is off would be a
/// silent no-op, and this command is the only way to turn it on. The output says it happened.
///
/// On an unset list the id becomes an explicit list of one. That narrows the boundary from "the
/// whole relay group" to that device, so [`Granted::narrowed`] is reported and printed.
pub fn grant(dir: &Path, device: &str) -> Result<Granted, TrustError> {
    let device = device.trim();
    if device.is_empty() {
        return Err(TrustError::EmptyDevice);
    }
    let current = read(dir);
    let (trusted, added, narrowed) = match &current.trusted {
        None => (vec![device.to_string()], true, true),
        Some(ids) if ids.iter().any(|id| id == device) => (ids.clone(), false, false),
        Some(ids) => {
            let mut next = ids.clone();
            next.push(device.to_string());
            (next, true, false)
        }
    };
    let enabled = !current.accept;
    // Nothing to write when the id is already listed and acceptance is already on: a `grant`
    // that changes nothing must not rewrite the file (and lose nothing by not trying).
    if !added && !enabled {
        return Ok(Granted { added, enabled, narrowed });
    }
    write(dir, true, &trusted)?;
    Ok(Granted { added, enabled, narrowed })
}

/// Remove `device` from the explicit list. The last removal leaves `[]`, which is "trust nobody"
/// and is kept as written rather than deleted: deleting the key would widen the boundary back to
/// the whole relay group.
pub fn revoke(dir: &Path, device: &str) -> Result<Revoked, TrustError> {
    let device = device.trim();
    if device.is_empty() {
        return Err(TrustError::EmptyDevice);
    }
    let current = read(dir);
    let Some(ids) = current.trusted.clone() else {
        return Err(TrustError::GroupWide(current.file));
    };
    if !ids.iter().any(|id| id == device) {
        return Ok(Revoked::NotListed);
    }
    let next: Vec<String> = ids.into_iter().filter(|id| id != device).collect();
    write(dir, current.accept, &next)?;
    Ok(Revoked::Removed { remaining: next.len() })
}

/// Prove that `text` — the document about to be written — loads through the real path with
/// exactly the `fleet` values asked for.
///
/// When this fires: the edit is a JSONC *text* edit, so it and the decoder can disagree about
/// which value is effective. A document that declares `fleet` twice is the live case —
/// `find_node_at_location` edits the first property while `serde_json` keeps the last, so the text
/// edit succeeds and the loader still sees the older block. A config merged by hand can easily
/// carry two. Without this check such a file would be written and the command would report success
/// over a block the server ignores. It is also the standing regression net for `normalize`, whose
/// whitelist rebuild would silently drop `fleet` (the Phase A1 blocker) and turn every grant into a
/// no-op that still printed success.
fn verify(text: &str, file: &Path, accept: bool, trusted: &[String]) -> Result<(), TrustError> {
    let read_back = match parse_info(text, &file.to_string_lossy()) {
        Some(info) => info.fleet.unwrap_or_default(),
        None => {
            return Err(TrustError::WouldNotLoad(
                file.to_path_buf(),
                "the edited document would be rejected by the config loader".to_string(),
            ));
        }
    };
    if read_back.accept_turn_config != Some(accept) || read_back.trusted_devices.as_deref() != Some(trusted) {
        return Err(TrustError::WouldNotLoad(
            file.to_path_buf(),
            format!(
                "the edited document loads with accept_turn_config={:?} and trusted_devices={:?}, not the values asked for",
                read_back.accept_turn_config, read_back.trusted_devices
            ),
        ));
    }
    Ok(())
}

/// Set both fields in the target file, after proving the document still loads with them.
fn write(dir: &Path, accept: bool, trusted: &[String]) -> Result<PathBuf, TrustError> {
    let file = write_target(dir);
    let text = read_text(&file)?;
    if rally_util::jsonc::parse(&text).is_err() {
        return Err(TrustError::InvalidFile(file));
    }
    let options = ModifyOptions::formatted();
    let fleet = Segment::Key("fleet".into());
    let accept_value = Value::Bool(accept);
    let trusted_value = Value::Array(trusted.iter().cloned().map(Value::String).collect());
    let edit = |text: &str, key: &str, value: &Value| {
        jsonc_edit::apply_modify(text, &[fleet.clone(), Segment::Key(key.to_string())], Some(value), &options)
            .map_err(|cause| TrustError::Edit { file: file.clone(), cause })
    };
    let next = edit(&text, "accept_turn_config", &accept_value)?;
    let next = edit(&next, "trusted_devices", &trusted_value)?;
    let next = if next.ends_with('\n') { next } else { format!("{next}\n") };

    // The real load path, before the file is touched. `normalize` rebuilds every document from a
    // whitelist, and a block it dropped would be written and then ignored by `rally serve`.
    verify(&next, &file, accept, trusted)?;

    persist(&file, &next)?;
    Ok(file)
}

fn read_text(file: &Path) -> Result<String, TrustError> {
    match std::fs::read_to_string(file) {
        Ok(text) if text.trim().is_empty() => Ok("{}\n".to_string()),
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("{}\n".to_string()),
        Err(e) => Err(TrustError::Io { path: file.to_path_buf(), source: e }),
    }
}

/// Write through a sibling temp file and rename, so a crash cannot leave a truncated config.
fn persist(file: &Path, text: &str) -> Result<(), TrustError> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| TrustError::Io { path: parent.to_path_buf(), source: e })?;
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "rally.json".into());
    let temp = file.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(|e| TrustError::Io { path: temp.clone(), source: e })?;
    let renamed = std::fs::rename(&temp, file);
    let _ = std::fs::remove_file(&temp);
    renamed.map_err(|e| TrustError::Io { path: file.to_path_buf(), source: e })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> PathBuf {
        PathBuf::from("/c/rally.json")
    }

    #[test]
    fn verify_accepts_a_document_that_reads_back_with_the_requested_values() {
        let text = r#"{ "fleet": { "accept_turn_config": true, "trusted_devices": ["dev_a"] } }"#;
        assert!(verify(text, &file(), true, &["dev_a".to_string()]).is_ok());
        // An explicit empty list is a real request, not "absent".
        let text = r#"{ "fleet": { "accept_turn_config": true, "trusted_devices": [] } }"#;
        assert!(verify(text, &file(), true, &[]).is_ok());
    }

    /// The guard is what stops a write whose block the loader would not honour. Each case below is
    /// a document the writer could produce while the *loader* sees something else; if `verify` is
    /// removed or weakened, these are the assertions that stop being checked.
    #[test]
    fn verify_rejects_a_document_whose_block_is_absent_or_different() {
        // The block is gone: exactly the Phase A1 failure (normalize drops `fleet`, or the file
        // never carried one and the edit landed somewhere the loader does not look).
        let err = verify("{}", &file(), true, &["dev_a".to_string()]).unwrap_err();
        assert!(matches!(err, TrustError::WouldNotLoad(..)), "{err:?}");

        // A different list: the loader would trust someone other than the caller asked for.
        let text = r#"{ "fleet": { "accept_turn_config": true, "trusted_devices": ["dev_z"] } }"#;
        assert!(matches!(verify(text, &file(), true, &["dev_a".to_string()]), Err(TrustError::WouldNotLoad(..))));

        // Acceptance off while the caller asked for on.
        let text = r#"{ "fleet": { "accept_turn_config": false, "trusted_devices": ["dev_a"] } }"#;
        assert!(matches!(verify(text, &file(), true, &["dev_a".to_string()]), Err(TrustError::WouldNotLoad(..))));

        // Unset list is not an empty list: granting to an unset block must not pass as "nobody".
        let text = r#"{ "fleet": { "accept_turn_config": true } }"#;
        assert!(matches!(verify(text, &file(), true, &[]), Err(TrustError::WouldNotLoad(..))));

        // A document the loader rejects outright.
        let text = r#"{ "fleet": { "accept_turn_config": "yes" } }"#;
        assert!(matches!(verify(text, &file(), true, &["dev_a".to_string()]), Err(TrustError::WouldNotLoad(..))));
    }
}
