//! Session-owned evidence sources for `webfetch` follow-ups.
//!
//! A fetch stores its full converted text and provenance here before anything is
//! selected inline. Handles are content identities, never filesystem paths: the
//! store only ever joins a validated `src_<hex>` id under the calling session's
//! own directory, and a stored `ownerSessionID` is checked again on every read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::util::now_ms;

/// Directory under Rally's data directory (`~/.local/share/rally`).
pub const DIRECTORY: &str = "research-sources";
const PREFIX: &str = "src_";
const ID_HEX_MIN: usize = 8;
const ID_HEX_MAX: usize = 64;
pub const METADATA_VERSION: u32 = 1;
/// Retained sources are bounded in count and bytes per session.
pub const MAX_SOURCES_PER_SESSION: usize = 32;
pub const MAX_SESSION_BYTES: u64 = 64 * 1024 * 1024;
/// One converted source's hard ceiling (the raw fetch cap is 5 MiB; conversion
/// can add markup, so the stored bound is larger but still finite).
pub const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
/// Sources expire; a handle is never claimed to be permanent.
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A validated source handle (`src_<hex>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceId(String);

impl SourceId {
    pub fn parse(raw: &str) -> Result<Self, SourceError> {
        let invalid = || SourceError::InvalidId(raw.chars().take(80).collect());
        let Some(hex) = raw.strip_prefix(PREFIX) else { return Err(invalid()) };
        if !(ID_HEX_MIN..=ID_HEX_MAX).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SourceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Provenance of one stored source. Edition fields are only set when the page
/// itself declared them; nothing is inferred from what a text "looks like".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceMetadata {
    pub version: u32,
    #[serde(rename = "sourceID")]
    pub source_id: String,
    #[serde(rename = "ownerSessionID")]
    pub owner_session_id: String,
    #[serde(rename = "requestedURL")]
    pub requested_url: String,
    #[serde(rename = "finalURL")]
    pub final_url: String,
    /// Redirect targets in the order they were followed (each was deny-checked).
    #[serde(default)]
    pub redirects: Vec<String>,
    #[serde(rename = "contentType")]
    pub content_type: String,
    pub format: String,
    #[serde(rename = "fetchedAt")]
    pub fetched_at: u64,
    /// Raw response body bytes before conversion.
    #[serde(rename = "fetchedBytes")]
    pub fetched_bytes: u64,
    /// Converted text bytes this store retains.
    #[serde(rename = "sourceBytes")]
    pub source_bytes: u64,
    #[serde(rename = "contentSha256")]
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, rename = "canonicalURL", skip_serializing_if = "Option::is_none")]
    pub canonical_url: Option<String>,
}

impl SourceMetadata {
    pub fn expired(&self, now: u64) -> bool {
        now.saturating_sub(self.fetched_at) > RETENTION.as_millis() as u64
    }
}

/// One loaded source: its provenance and exact converted text.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredSource {
    pub metadata: SourceMetadata,
    pub text: String,
}

/// Compact listing entry, also the manifest vocabulary core can re-render.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceSummary {
    pub source_id: String,
    pub requested_url: String,
    pub final_url: String,
    /// Redirect targets, kept for current URL-policy checks on a listing.
    pub redirects: Vec<String>,
    pub title: Option<String>,
    pub edition: Option<String>,
    pub format: String,
    pub source_bytes: u64,
    pub fetched_at: u64,
}

impl SourceSummary {
    /// One line, bounded so a listing stays cheap after compaction.
    pub fn manifest_line(&self) -> String {
        let mut label = self.title.as_deref().map(|title| shorten(title, 80)).unwrap_or_else(|| shorten(&self.requested_url, 80));
        if let Some(edition) = &self.edition {
            label.push_str(" · ");
            label.push_str(&shorten(edition, 60));
        }
        format!("{} · {label} · {} B · {}", self.source_id, self.source_bytes, date(self.fetched_at))
    }
}

fn shorten(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn date(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| ms.to_string())
}

/// Why a source operation failed. Every variant has an explicit model message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The handle is not `src_<hex>`.
    InvalidId(String),
    /// No source with this id is retained for the session.
    NotFound(String),
    /// The source is older than [`RETENTION`] and no longer readable.
    Expired(String),
    /// The source belongs to another session.
    Denied(String),
    /// The session's retained sources are full and none can be evicted.
    Full(String),
    /// The Rally data directory could not be read or written.
    Storage(String),
}

impl SourceError {
    pub fn message(&self) -> String {
        match self {
            SourceError::InvalidId(id) => {
                format!("Invalid source id {}: expected src_ followed by hexadecimal characters.", crate::util::js::quote(id))
            }
            SourceError::NotFound(id) => format!("Source {id} not found: it was evicted or never stored in this session."),
            SourceError::Expired(id) => {
                format!("Source {id} expired: retained sources are kept for {} days.", RETENTION.as_secs() / 86_400)
            }
            SourceError::Denied(id) => format!("Source {id} is not available in this session."),
            SourceError::Full(message) => format!("Source storage is full: {message}"),
            SourceError::Storage(message) => format!("Source storage error: {message}"),
        }
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for SourceError {}

fn storage(error: std::io::Error, path: &Path) -> SourceError {
    SourceError::Storage(format!("{}: {error}", path.display()))
}

/// The session-scoped store. Construction has no side effects; directories are
/// created only when a source is saved.
#[derive(Debug, Clone)]
pub struct SourceStore {
    root: PathBuf,
    session_id: String,
}

impl SourceStore {
    pub fn open(global: &rally_util::Global, session_id: &str) -> Self {
        Self { root: global.data.join(DIRECTORY), session_id: session_id.to_string() }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The session's own directory (hashed so a session id can never escape the root).
    pub fn directory(&self) -> PathBuf {
        let digest = rally_util::hash::sha256(self.session_id.as_bytes());
        self.root.join(&digest[..16])
    }

    fn metadata_path(&self, id: &SourceId) -> PathBuf {
        self.directory().join(format!("{}.json", id.as_str()))
    }

    fn content_path(&self, id: &SourceId) -> PathBuf {
        self.directory().join(format!("{}.content", id.as_str()))
    }

    /// Store the full converted text and return the number of older sources evicted to make room.
    ///
    /// The content file is written before the metadata: a metadata file is the commit marker,
    /// so a crash never exposes a handle whose text is missing.
    pub fn save(&self, metadata: &SourceMetadata, content: &str) -> Result<usize, SourceError> {
        self.save_pinned(metadata, content, &[])
    }

    /// [`SourceStore::save`], keeping the sources the current turn still references: `pinned`
    /// handles are never evicted for space (they still expire), but they do count toward the
    /// hard caps. Saves in one process are serialized so the caps cannot be raced past.
    pub fn save_pinned(&self, metadata: &SourceMetadata, content: &str, pinned: &[String]) -> Result<usize, SourceError> {
        if content.len() as u64 > MAX_SOURCE_BYTES {
            return Err(SourceError::Storage(format!(
                "source is {} bytes, over the {MAX_SOURCE_BYTES} byte limit",
                content.len()
            )));
        }
        let id = SourceId::parse(&metadata.source_id)?;
        // The stored record is authoritative for its own integrity fields.
        let mut metadata = metadata.clone();
        metadata.version = METADATA_VERSION;
        metadata.source_bytes = content.len() as u64;
        metadata.content_sha256 = rally_util::hash::sha256(content.as_bytes());
        let _guard = SAVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = self.directory();
        create_private_dir(&dir)?;
        let evicted = self.prune(&id, content.len() as u64, pinned)?;
        let content_path = self.content_path(&id);
        write_private(&content_path, content.as_bytes())?;
        let json = serde_json::to_vec(&metadata).map_err(|e| SourceError::Storage(e.to_string()))?;
        if let Err(error) = write_private(&self.metadata_path(&id), &json) {
            // The metadata file is the commit marker; an uncommitted content file is removed.
            let _ = std::fs::remove_file(&content_path);
            return Err(error);
        }
        Ok(evicted)
    }

    pub fn load(&self, id: &SourceId) -> Result<StoredSource, SourceError> {
        let path = self.metadata_path(id);
        let raw = match std::fs::read(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(SourceError::NotFound(id.to_string())),
            Err(error) => return Err(storage(error, &path)),
        };
        let metadata: SourceMetadata = serde_json::from_slice(&raw).map_err(|e| SourceError::Storage(format!("{}: {e}", path.display())))?;
        if metadata.version != METADATA_VERSION {
            return Err(SourceError::Storage(format!(
                "{}: unsupported source metadata version {}",
                path.display(),
                metadata.version
            )));
        }
        if metadata.source_id != id.as_str() {
            return Err(SourceError::Storage(format!("{}: source id mismatch", path.display())));
        }
        if metadata.owner_session_id != self.session_id {
            return Err(SourceError::Denied(id.to_string()));
        }
        if metadata.expired(now_ms()) {
            return Err(SourceError::Expired(id.to_string()));
        }
        if metadata.source_bytes > MAX_SOURCE_BYTES {
            return Err(SourceError::Storage(format!(
                "{}: recorded size {} exceeds the {MAX_SOURCE_BYTES} byte limit",
                path.display(),
                metadata.source_bytes
            )));
        }
        let content_path = self.content_path(id);
        let file = match std::fs::File::open(&content_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(SourceError::Storage(format!("{}: source text is missing", content_path.display())));
            }
            Err(error) => return Err(storage(error, &content_path)),
        };
        let file_len = file.metadata().map_err(|e| storage(e, &content_path))?.len();
        if file_len != metadata.source_bytes {
            return Err(SourceError::Storage(format!(
                "{}: size {file_len} does not match recorded {}",
                content_path.display(),
                metadata.source_bytes
            )));
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| storage(e, &content_path))?;
        if bytes.len() as u64 != metadata.source_bytes {
            return Err(SourceError::Storage(format!("{}: bounded read disagreed with recorded size", content_path.display())));
        }
        if rally_util::hash::sha256(&bytes) != metadata.content_sha256 {
            return Err(SourceError::Storage(format!("{}: content hash mismatch", content_path.display())));
        }
        let text = String::from_utf8(bytes).map_err(|_| SourceError::Storage(format!("{}: source text is not UTF-8", content_path.display())))?;
        Ok(StoredSource { metadata, text })
    }

    /// This session's retained sources, newest first. Expired entries are omitted.
    pub fn list(&self) -> Result<Vec<SourceSummary>, SourceError> {
        let dir = self.directory();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(storage(error, &dir)),
        };
        let now = now_ms();
        let mut sources = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| storage(e, &dir))?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = std::fs::read(&path) else { continue };
            let Ok(metadata) = serde_json::from_slice::<SourceMetadata>(&raw) else { continue };
            if metadata.version != METADATA_VERSION || metadata.source_bytes > MAX_SOURCE_BYTES {
                continue;
            }
            if metadata.owner_session_id != self.session_id || metadata.expired(now) {
                continue;
            }
            sources.push(SourceSummary {
                source_id: metadata.source_id,
                requested_url: metadata.requested_url,
                final_url: metadata.final_url,
                redirects: metadata.redirects,
                title: metadata.title,
                edition: metadata.edition,
                format: metadata.format,
                source_bytes: metadata.source_bytes,
                fetched_at: metadata.fetched_at,
            });
        }
        sources.sort_by(|a, b| b.fetched_at.cmp(&a.fetched_at).then_with(|| a.source_id.cmp(&b.source_id)));
        Ok(sources)
    }

    /// A compact manifest that survives compaction: ids, labels, sizes and dates.
    pub fn manifest(&self, max_lines: usize) -> Result<String, SourceError> {
        let sources = self.list()?;
        if sources.is_empty() {
            return Ok("[session sources: none retained]".into());
        }
        let mut lines = vec![format!("[session sources: {} retained]", sources.len())];
        for source in sources.iter().take(max_lines) {
            lines.push(source.manifest_line());
        }
        if sources.len() > max_lines {
            lines.push(format!("[{} more not shown; narrow with a smaller limit]", sources.len() - max_lines));
        }
        Ok(lines.join("\n"))
    }

    /// Delete expired sources, then the oldest unpinned sources until `incoming` fits the
    /// count and byte caps. Pinned sources count toward the caps but are never evicted; if
    /// they alone fill the store this fails with [`SourceError::Full`] before anything is
    /// deleted. Returns how many were evicted.
    fn prune(&self, incoming: &SourceId, incoming_bytes: u64, pinned: &[String]) -> Result<usize, SourceError> {
        struct Entry {
            fetched_at: u64,
            bytes: u64,
            id: SourceId,
            pinned: bool,
        }
        let dir = self.directory();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(storage(error, &dir)),
        };
        let now = now_ms();
        let mut retained: Vec<Entry> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| storage(e, &dir))?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = std::fs::read(&path) else { continue };
            let Ok(metadata) = serde_json::from_slice::<SourceMetadata>(&raw) else { continue };
            if metadata.version != METADATA_VERSION {
                continue;
            }
            let Ok(id) = SourceId::parse(&metadata.source_id) else { continue };
            if &id == incoming {
                continue;
            }
            let expired = metadata.owner_session_id != self.session_id || metadata.expired(now);
            if expired {
                remove_source(&dir, &id);
                continue;
            }
            let pinned = pinned.iter().any(|held| held.as_str() == id.as_str());
            retained.push(Entry { fetched_at: metadata.fetched_at, bytes: metadata.source_bytes, id, pinned });
        }
        retained.sort_by(|a, b| a.fetched_at.cmp(&b.fetched_at).then_with(|| a.id.as_str().cmp(b.id.as_str())));
        let mut projected_count = retained.len();
        let mut projected_bytes: u64 = retained.iter().map(|entry| entry.bytes).sum();
        let mut victims: Vec<SourceId> = Vec::new();
        for entry in &retained {
            if projected_count < MAX_SOURCES_PER_SESSION && projected_bytes.saturating_add(incoming_bytes) <= MAX_SESSION_BYTES {
                break;
            }
            if entry.pinned {
                continue;
            }
            victims.push(entry.id.clone());
            projected_count -= 1;
            projected_bytes = projected_bytes.saturating_sub(entry.bytes);
        }
        if projected_count >= MAX_SOURCES_PER_SESSION || projected_bytes.saturating_add(incoming_bytes) > MAX_SESSION_BYTES {
            return Err(SourceError::Full(format!(
                "{} sources ({projected_bytes} bytes) are retained and pinned; nothing evictable. Sources expire after {} days.",
                projected_count,
                RETENTION.as_secs() / 86_400
            )));
        }
        for id in &victims {
            remove_source(&dir, id);
        }
        Ok(victims.len())
    }
}

fn remove_source(dir: &Path, id: &SourceId) {
    let _ = std::fs::remove_file(dir.join(format!("{}.json", id.as_str())));
    let _ = std::fs::remove_file(dir.join(format!("{}.content", id.as_str())));
}

fn create_private_dir(dir: &Path) -> Result<(), SourceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        // The mode is set at creation, not after: no window with a wider mode.
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir).map_err(|e| storage(e, dir))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| storage(e, dir))?;
    Ok(())
}

/// Serializes saves in this process so cap accounting and file writes cannot interleave.
static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = dir.join(format!(".tmp-{}-{counter}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Private at creation; never write then chmod.
        options.mode(0o600);
    }
    let mut file = match options.open(&temp) {
        Ok(file) => file,
        Err(error) => return Err(storage(error, &temp)),
    };
    let written = match file.write_all(bytes) {
        Ok(()) => file.sync_all(),
        Err(error) => Err(error),
    };
    drop(file);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(storage(error, &temp));
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(storage(error, path));
    }
    Ok(())
}

/// Stable content identity within one session: the same URL and converted text
/// map to the same handle, while a different edition, format or redirect target
/// gets a new one.
pub fn create_source_id(session_id: &str, requested_url: &str, final_url: &str, format: &str, content: &str) -> SourceId {
    let mut input = Vec::with_capacity(content.len() + 256);
    for part in [session_id, requested_url, final_url, format] {
        input.extend_from_slice(part.as_bytes());
        input.push(0);
    }
    input.extend_from_slice(content.as_bytes());
    let digest = rally_util::hash::sha256(&input);
    SourceId(format!("{PREFIX}{}", &digest[..24]))
}

#[cfg(test)]
pub(crate) fn test_metadata(session_id: &str, id: &SourceId, fetched_at: u64) -> SourceMetadata {
    SourceMetadata {
        version: METADATA_VERSION,
        source_id: id.as_str().into(),
        owner_session_id: session_id.into(),
        requested_url: "https://example.com/page".into(),
        final_url: "https://example.com/page".into(),
        redirects: Vec::new(),
        content_type: "text/plain".into(),
        format: "text".into(),
        fetched_at,
        fetched_bytes: 10,
        source_bytes: 5,
        content_sha256: "0".repeat(64),
        title: Some("Example".into()),
        edition: None,
        author: None,
        published: None,
        language: None,
        canonical_url: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_global(dir: &Path) -> rally_util::Global {
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global
    }

    #[test]
    fn sources_are_session_owned_and_reloadable() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        let id = create_source_id("ses_a", "https://e/a", "https://e/a", "text", "body");
        store.save(&test_metadata("ses_a", &id, crate::util::now_ms()), "body").unwrap();
        assert_eq!(store.load(&id).unwrap().text, "body");
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(store.manifest(5).unwrap().contains(id.as_str()));

        // Another session neither lists nor loads it (no existence oracle).
        let other = SourceStore::open(&global, "ses_b");
        assert!(other.list().unwrap().is_empty());
        assert_eq!(other.load(&id).unwrap_err(), SourceError::NotFound(id.to_string()));

        // Owner metadata is checked again even inside the right directory.
        let foreign_id = create_source_id("ses_a", "https://e/b", "https://e/b", "text", "secret");
        store.save(&test_metadata("ses_b", &foreign_id, crate::util::now_ms()), "secret").unwrap();
        assert_eq!(store.load(&foreign_id).unwrap_err(), SourceError::Denied(foreign_id.to_string()));
    }

    #[test]
    fn pinned_sources_survive_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        let pinned = create_source_id("ses_a", "https://e/pinned", "https://e/pinned", "text", "pinned");
        store.save(&test_metadata("ses_a", &pinned, crate::util::now_ms()), "pinned").unwrap();
        for index in 0..(MAX_SOURCES_PER_SESSION + 4) {
            let url = format!("https://e/{index}");
            let id = create_source_id("ses_a", &url, &url, "text", "body");
            let metadata = test_metadata("ses_a", &id, crate::util::now_ms() + index as u64);
            store.save_pinned(&metadata, "body", &[pinned.as_str().to_string()]).unwrap();
        }
        assert!(store.load(&pinned).is_ok(), "a pinned source is not evicted");
        assert_eq!(store.list().unwrap().len(), MAX_SOURCES_PER_SESSION);
    }

    #[test]
    fn pinned_full_is_an_explicit_storage_error() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        let mut pin: Vec<String> = Vec::new();
        for index in 0..MAX_SOURCES_PER_SESSION {
            let url = format!("https://e/pinned/{index}");
            let id = create_source_id("ses_a", &url, &url, "text", "body");
            pin.push(id.as_str().to_string());
            store.save_pinned(&test_metadata("ses_a", &id, crate::util::now_ms() + index as u64), "body", &pin).unwrap();
        }
        let url = "https://e/overflow";
        let id = create_source_id("ses_a", url, url, "text", "overflow");
        let mut all = pin.clone();
        all.push(id.as_str().to_string());
        let error = store.save_pinned(&test_metadata("ses_a", &id, crate::util::now_ms()), "overflow", &all).unwrap_err();
        assert!(matches!(&error, SourceError::Full(_)), "{error:?}");
        // A failed save evicts nothing.
        assert_eq!(store.list().unwrap().len(), MAX_SOURCES_PER_SESSION);
    }

    #[test]
    fn concurrent_saves_stay_within_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        std::thread::scope(|scope| {
            for worker in 0..8u64 {
                let store = store.clone();
                scope.spawn(move || {
                    for index in 0..8u64 {
                        let url = format!("https://e/{worker}/{index}");
                        let id = create_source_id("ses_a", &url, &url, "text", "body");
                        let metadata = test_metadata("ses_a", &id, crate::util::now_ms() + worker * 8 + index);
                        store.save(&metadata, "body").unwrap();
                    }
                });
            }
        });
        assert!(store.list().unwrap().len() <= MAX_SOURCES_PER_SESSION);
    }

    #[test]
    fn corrupt_sources_are_reported_not_served() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        let id = create_source_id("ses_a", "https://e/c", "https://e/c", "text", "good");
        store.save(&test_metadata("ses_a", &id, crate::util::now_ms()), "good").unwrap();
        let content = store.directory().join(format!("{}.content", id.as_str()));
        std::fs::write(&content, b"tampered").unwrap();
        let error = store.load(&id).unwrap_err();
        assert!(matches!(&error, SourceError::Storage(_)), "{error:?}");
        assert!(error.message().contains("size"), "{}", error.message());

        let metadata_path = store.directory().join(format!("{}.json", id.as_str()));
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
        value["version"] = serde_json::json!(99);
        std::fs::write(&metadata_path, serde_json::to_vec(&value).unwrap()).unwrap();
        let error = store.load(&id).unwrap_err();
        assert!(error.message().contains("version"), "{}", error.message());
    }

    #[test]
    fn expired_sources_are_reported_and_ids_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let global = test_global(dir.path());
        let store = SourceStore::open(&global, "ses_a");
        let id = create_source_id("ses_a", "https://e/old", "https://e/old", "text", "old");
        let eight_days = 8 * 24 * 60 * 60 * 1_000;
        store.save(&test_metadata("ses_a", &id, crate::util::now_ms().saturating_sub(eight_days)), "old").unwrap();
        assert_eq!(store.load(&id).unwrap_err(), SourceError::Expired(id.to_string()));
        assert!(SourceId::parse("src_nothex").is_err());
        assert!(SourceId::parse("src_0123abcd").is_ok());
        assert!(SourceId::parse("../../etc/passwd").is_err());
    }
}
