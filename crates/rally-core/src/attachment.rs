//! Prompt attachment materialization (`core/session/prompt.ts`) and MIME sniffing (`core/mime.ts`).

use std::path::{Path, PathBuf};

use base64::Engine;
use rally_schema::types::{AttachmentSource, FileAttachment, Mention};
use serde_json::Value;

pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct AttachmentError {
    pub uri: String,
    pub message: String,
}

/// `Mime.detect`
pub fn detect(bytes: &[u8]) -> &'static str {
    let at = |off: usize, p: &[u8]| bytes.len() >= off + p.len() && &bytes[off..off + p.len()] == p;
    if at(0, &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        return "image/png";
    }
    if at(0, &[0xff, 0xd8, 0xff]) {
        return "image/jpeg";
    }
    if at(0, b"GIF8") {
        return "image/gif";
    }
    if at(0, b"BM") {
        return "image/bmp";
    }
    if at(0, b"%PDF-") {
        return "application/pdf";
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return "image/webp";
    }
    if let Some(mime) = rally_ai::media::iso_bmff_media_type(bytes) {
        return mime;
    }
    if let Some(mime) = rally_ai::media::detect_media_type(bytes) {
        return mime;
    }
    if is_text(bytes) { "text/plain" } else { "application/octet-stream" }
}

fn is_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.contains(&0) {
        return false;
    }
    // TextDecoder fatal + stream: an incomplete trailing sequence is allowed.
    match std::str::from_utf8(bytes) {
        Ok(_) => {}
        Err(e) if e.error_len().is_none() => {}
        Err(_) => return false,
    }
    let controls = bytes.iter().filter(|b| **b < 9 || (**b > 13 && **b < 32)).count();
    controls as f64 / bytes.len() as f64 <= 0.3
}

pub struct Input {
    pub uri: String,
    /// Source metadata the client already knows (`PromptInput.FileAttachment.source`), kept for inline data.
    pub source: Option<AttachmentSource>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub mention: Option<Mention>,
}

fn label(input: &Input) -> String {
    input.name.clone().unwrap_or_else(|| if input.uri.starts_with("data:") { "inline attachment".into() } else { input.uri.clone() })
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    // decodeURIComponent throws on invalid UTF-8 sequences
    std::str::from_utf8(&out).ok()?;
    Some(out)
}

fn decode_data_url(uri: &str, label: &str) -> Result<Vec<u8>, AttachmentError> {
    let err = || AttachmentError { uri: label.into(), message: format!("Invalid attachment data URL: {label}") };
    let comma = uri.find(',').ok_or_else(err)?;
    let metadata = &uri[5..comma];
    let payload = &uri[comma + 1..];
    if !metadata.split(';').any(|p| p.eq_ignore_ascii_case("base64")) {
        return percent_decode(payload).ok_or_else(err);
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(payload).map_err(|_| err())?;
    if base64::engine::general_purpose::STANDARD.encode(&bytes) != payload {
        return Err(err());
    }
    Ok(bytes)
}

fn positive_int(v: Option<String>) -> Option<usize> {
    let n: f64 = v?.parse().ok()?;
    (n.fract() == 0.0 && n > 0.0).then_some(n as usize)
}

struct Resolved {
    bytes: Vec<u8>,
    source: AttachmentSource,
    start: Option<usize>,
    end: Option<usize>,
    name: Option<String>,
    mime: Option<String>,
}

fn read_file(uri: &str) -> Result<Resolved, AttachmentError> {
    let e = |m: String| AttachmentError { uri: uri.into(), message: m };
    let mut url = url::Url::parse(uri).map_err(|_| e(format!("Invalid attachment URI: {uri}")))?;
    if url.scheme() != "file" {
        return Err(e(format!("Unsupported attachment URI: {uri}")));
    }
    let q = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let (start, end) = (positive_int(q("start")), positive_int(q("end")));
    url.set_query(None);
    url.set_fragment(None);
    let target = url.to_file_path().map_err(|_| e(format!("Invalid file URI: {uri}")))?;
    let unable = || e(format!("Unable to read attachment: {uri}"));
    let meta = std::fs::metadata(&target).map_err(|_| unable())?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
    if meta.is_dir() {
        let mut entries: Vec<(bool, String)> = std::fs::read_dir(&target)
            .map_err(|_| unable())?
            .flatten()
            .filter_map(|en| {
                let t = en.file_type().ok()?;
                (t.is_file() || t.is_dir()).then(|| (t.is_dir(), en.file_name().to_string_lossy().into_owned()))
            })
            .collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| crate::instructions::locale_compare(&a.1, &b.1)));
        let sep = std::path::MAIN_SEPARATOR.to_string();
        let listing = entries.iter().map(|(d, n)| format!("{n}{}", if *d { sep.as_str() } else { "" })).collect::<Vec<_>>().join("\n");
        return Ok(Resolved {
            bytes: listing.into_bytes(),
            source: AttachmentSource::Uri { uri: uri.into() },
            start: None,
            end: None,
            name,
            mime: Some("application/x-directory".into()),
        });
    }
    if !meta.is_file() {
        return Err(e(format!("Attachment is not a file: {uri}")));
    }
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(e(format!("Attachment exceeds the {MAX_ATTACHMENT_BYTES} byte limit: {uri}")));
    }
    let bytes = std::fs::read(&target).map_err(|_| unable())?;
    Ok(Resolved { bytes, source: AttachmentSource::Uri { uri: uri.into() }, start, end, name, mime: None })
}

/// Optional image normalizer (resize/re-encode); returns (base64, mime).
pub type ImageNormalizer<'a> = &'a (dyn Fn(&str, &str, &str) -> Result<(String, String), String> + Sync);

/// Reads a stored media blob by hash (`SessionBlob.read`): `(mime, bytes)` while some message references it.
pub type BlobReader<'a> = &'a (dyn Fn(&str) -> Option<(String, Vec<u8>)> + Sync);

/// Image types the resizer can decode; others such as HEIC and AVIF go to the provider unchanged.
pub const RESIZABLE_IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"];

pub fn materialize(input: &Input, normalize: Option<ImageNormalizer>) -> Result<FileAttachment, AttachmentError> {
    materialize_with(input, normalize, None)
}

/// `materializeAttachment`, with stored blobs for `media:` refs (a ref a client got from an
/// `experimental-media-uri` read, sent back as an attachment; its bytes were normalized when first admitted).
pub fn materialize_with(input: &Input, normalize: Option<ImageNormalizer>, blobs: Option<BlobReader>) -> Result<FileAttachment, AttachmentError> {
    if rally_storage::stored::is_media_ref(&input.uri) {
        let blob = blobs.and_then(|read| read(&input.uri["media:".len()..]));
        let Some((mime, bytes)) = blob else {
            return Err(AttachmentError { uri: input.uri.clone(), message: format!("Attachment is no longer stored: {}", input.uri) });
        };
        return Ok(FileAttachment {
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
            mime,
            source: input.source.clone().unwrap_or(AttachmentSource::Inline),
            name: input.name.clone(),
            description: input.description.clone(),
            mention: input.mention.clone(),
        });
    }
    let label = label(input);
    let resolved = if input.uri.starts_with("data:") {
        Resolved {
            bytes: decode_data_url(&input.uri, &label)?,
            source: input.source.clone().unwrap_or(AttachmentSource::Inline),
            start: None,
            end: None,
            name: None,
            mime: None,
        }
    } else {
        read_file(&input.uri)?
    };
    if resolved.bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentError { uri: label.clone(), message: format!("Attachment exceeds the {MAX_ATTACHMENT_BYTES} byte limit: {label}") });
    }
    let mime = resolved.mime.clone().unwrap_or_else(|| detect(&resolved.bytes).to_string());
    let content = match (mime.as_str(), resolved.start) {
        ("text/plain", Some(start)) => {
            let text = String::from_utf8_lossy(&resolved.bytes);
            let lines: Vec<&str> = text.split('\n').collect();
            let from = (start - 1).min(lines.len());
            let to = resolved.end.unwrap_or(lines.len()).min(lines.len()).max(from);
            lines[from..to].join("\n").into_bytes()
        }
        _ => resolved.bytes,
    };
    let mut data = base64::engine::general_purpose::STANDARD.encode(&content);
    let mut mime = mime;
    if RESIZABLE_IMAGE_MIMES.contains(&mime.as_str()) {
        if let Some(n) = normalize {
            let (d, m) = n(&label, &data, &mime).map_err(|message| AttachmentError { uri: label.clone(), message })?;
            data = d;
            mime = m;
        }
    }
    Ok(FileAttachment {
        data,
        mime,
        source: resolved.source,
        name: input.name.clone().or(resolved.name),
        description: input.description.clone(),
        mention: input.mention.clone(),
    })
}

/// Audio types the composer accepts end-to-end (native media where the
/// model supports it, a tool-readable file reference where it does not).
pub const AUDIO_MIMES: &[&str] = &[
    "audio/mpeg",
    "audio/wav",
    "audio/x-wav",
    "audio/ogg",
    "audio/flac",
    "audio/x-flac",
    "audio/mp4",
    "audio/aac",
    "audio/webm",
];

fn audio_extension(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "audio/webm" => "webm",
        _ => return None,
    })
}

/// Persist an inline audio attachment under Rally's own data directory
/// (content-addressed) and point its source at that file, so a model
/// without audio input still leaves the agent a path its tools can
/// process (transcribe, probe, convert). Non-audio and already-file
/// attachments pass through unchanged. The bytes stay in the session
/// record too, so native-audio models keep receiving the media part.
pub fn persist_audio_reference(
    file: &mut FileAttachment,
    directory: &Path,
) -> Result<(), AttachmentError> {
    let Some(extension) = audio_extension(&file.mime) else { return Ok(()) };
    if matches!(file.source, AttachmentSource::Uri { .. }) {
        return Ok(());
    }
    let label = file.name.clone().unwrap_or_else(|| "inline attachment".into());
    let err = |message: String| AttachmentError { uri: label.clone(), message };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&file.data)
        .map_err(|_| err(format!("Invalid attachment data: {label}")))?;
    use sha2::Digest;
    let hash = format!("{:x}", sha2::Sha256::digest(&bytes));
    std::fs::create_dir_all(directory)
        .map_err(|e| err(format!("Could not store audio attachment {label}: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
    }
    let path = directory.join(format!("{hash}.{extension}"));
    // Trust an existing content-addressed file only if it is a regular
    // file (not a planted symlink) whose bytes hash to its name.
    let existing_ok = std::fs::symlink_metadata(&path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
        && std::fs::read(&path)
            .map(|existing| format!("{:x}", sha2::Sha256::digest(&existing)) == hash)
            .unwrap_or(false);
    if !existing_ok {
        // Unique tmp per writer: concurrent prompts with the same audio
        // must not share (and truncate) one .part file.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = directory.join(format!(".{hash}.{}-{seq}.part", std::process::id()));
        let write_tmp = || -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            use std::io::Write;
            options.open(&tmp)?.write_all(&bytes)
        };
        write_tmp()
            .and_then(|()| std::fs::rename(&tmp, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                err(format!("Could not store audio attachment {label}: {e}"))
            })?;
    }
    let uri = url::Url::from_file_path(&path)
        .map(|u| u.to_string())
        .map_err(|()| err(format!("Could not reference audio attachment {label}")))?;
    file.source = AttachmentSource::Uri { uri };
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Hook attachments (`session.prompt`, the UserPromptSubmit equivalent)
//
// A prompt hook may attach context to the prompt it returns, Claude Code style: an
// `attachments` array on the returned `prompt` (also accepted at the top level of the hook
// output and under `hookSpecificOutput`, for hooks ported from that shape). Each entry is
// `{ "type": "text", "content": "…", "name"? }` or `{ "type": "file", "path": "…", "name"? }`;
// `type` may be omitted when exactly one of `content` / `path` is present. No `attachments`
// key (every hook written before this) is a no-op, so the schema is backward compatible.
//
// Hook output is plugin-controlled, so attachments are treated as untrusted input, unlike a
// user's own file picks: file paths are jailed to the workspace (the project directory),
// counts and sizes are capped well below `MAX_ATTACHMENT_BYTES`, and anything that looks
// like a secret — by file name or by content — is refused outright. A refusal fails the
// prompt with the reason instead of silently dropping the attachment, so a hook author
// learns their attachment never reached the model. Accepted attachments become ordinary
// prompt file attachments labelled `hook attachment` in their description, which is how
// `lower` presents them as context parts next to the user's text.

/// Most attachments one prompt hook may add.
pub const MAX_HOOK_ATTACHMENTS: usize = 16;
/// Largest inline `text` attachment, in bytes.
pub const MAX_HOOK_TEXT_BYTES: usize = 256 * 1024;
/// Largest `file` attachment, in bytes (images included; they are normalized like user picks).
pub const MAX_HOOK_FILE_BYTES: usize = 5 * 1024 * 1024;
/// Largest combined size of one hook's attachments, in bytes.
pub const MAX_HOOK_ATTACHMENTS_TOTAL_BYTES: usize = 8 * 1024 * 1024;
/// The description every hook attachment carries into the prompt context.
pub const HOOK_ATTACHMENT_LABEL: &str = "hook attachment";

/// The `attachments` value a `session.prompt` hook returned, wherever it put it:
/// `prompt.attachments` (canonical), top-level `attachments`, or
/// `hookSpecificOutput.attachments`. `None` when the hook returned none.
pub fn hook_attachments(out: &Value) -> Option<&Value> {
    out.pointer("/prompt/attachments")
        .filter(|v| !v.is_null())
        .or_else(|| out.get("attachments").filter(|v| !v.is_null()))
        .or_else(|| out.pointer("/hookSpecificOutput/attachments").filter(|v| !v.is_null()))
}

fn hook_err(message: String) -> AttachmentError {
    AttachmentError { uri: HOOK_ATTACHMENT_LABEL.into(), message }
}

/// A display name safe to print in the prompt: no separators or control characters, capped.
fn hook_name(raw: Option<&str>, fallback: &str) -> String {
    let cleaned: String = raw
        .unwrap_or(fallback)
        .chars()
        .map(|c| if c.is_control() || c == '/' || c == '\\' { ' ' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    let name: String = cleaned.chars().take(128).collect();
    if name.is_empty() { fallback.to_string() } else { name }
}

/// Whether a path (any component, or the file name) names something secret-bearing.
fn secret_path(path: &Path) -> bool {
    let mut components = path.components().peekable();
    while let Some(c) = components.next() {
        let part = c.as_os_str().to_string_lossy().to_lowercase();
        if matches!(part.as_str(), ".ssh" | ".aws" | ".gnupg" | ".kube") {
            return true;
        }
        if components.peek().is_none() {
            return part == ".env"
                || part.starts_with(".env.")
                || matches!(part.as_str(), ".netrc" | ".npmrc" | "credentials" | ".git-credentials")
                || part.starts_with("credentials.")
                || part.contains("secret")
                || part.contains("private-key")
                || part.contains("private_key")
                || [".pem", ".key", ".p12", ".pfx", ".kdbx", ".keystore"].iter().any(|ext| part.ends_with(ext))
                || (["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|n| part == *n || part.starts_with(&format!("{n}.")))
                    && !part.ends_with(".pub"));
        }
    }
    false
}

/// Whether text content carries a recognisable credential. Deliberately narrow, high-signal
/// shapes only (key blocks and prefixed provider tokens), so ordinary source files pass.
fn secret_content(text: &str) -> bool {
    if text.contains("PRIVATE KEY-----") || text.contains("BEGIN OPENSSH") {
        return true;
    }
    // `prefix` followed by at least `min` token characters.
    let prefixed = |prefix: &str, min: usize, token: fn(char) -> bool| {
        text.match_indices(prefix).any(|(i, _)| text[i + prefix.len()..].chars().take_while(|c| token(*c)).count() >= min)
    };
    let alnum = |c: char| c.is_ascii_alphanumeric();
    let token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    prefixed("AKIA", 16, |c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || prefixed("ghp_", 20, alnum)
        || prefixed("github_pat_", 20, token)
        || prefixed("sk-ant-", 20, token)
        || prefixed("sk-proj-", 20, token)
        || prefixed("xoxb-", 10, token)
        || prefixed("xoxp-", 10, token)
        || prefixed("AIza", 35, token)
}

/// Reads one jailed hook file: `path` (relative to `workspace`, or absolute inside it) must
/// resolve — symlinks included — to a regular file under the canonical workspace.
fn read_hook_file(workspace: &Path, path: &str) -> Result<(PathBuf, Vec<u8>), AttachmentError> {
    let root = workspace
        .canonicalize()
        .map_err(|_| hook_err(format!("Hook attachment refused: workspace {} is unavailable", workspace.display())))?;
    let given = Path::new(path);
    let joined = if given.is_absolute() { given.to_path_buf() } else { root.join(given) };
    let target = joined
        .canonicalize()
        .map_err(|_| hook_err(format!("Hook attachment refused: cannot read file {path}")))?;
    if !target.starts_with(&root) {
        return Err(hook_err(format!("Hook attachment refused: {path} is outside the workspace")));
    }
    if secret_path(&target) {
        return Err(hook_err(format!(
            "Hook attachment refused: {} looks like a secret file",
            target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.into())
        )));
    }
    let meta = std::fs::metadata(&target).map_err(|_| hook_err(format!("Hook attachment refused: cannot read file {path}")))?;
    if !meta.is_file() {
        return Err(hook_err(format!("Hook attachment refused: {path} is not a file")));
    }
    if meta.len() as usize > MAX_HOOK_FILE_BYTES {
        return Err(hook_err(format!(
            "Hook attachment refused: {path} exceeds the {MAX_HOOK_FILE_BYTES} byte hook file limit"
        )));
    }
    let bytes = std::fs::read(&target).map_err(|_| hook_err(format!("Hook attachment refused: cannot read file {path}")))?;
    if bytes.len() > MAX_HOOK_FILE_BYTES {
        return Err(hook_err(format!(
            "Hook attachment refused: {path} exceeds the {MAX_HOOK_FILE_BYTES} byte hook file limit"
        )));
    }
    Ok((target, bytes))
}

/// Materializes a prompt hook's `attachments` array into prompt file attachments labelled
/// [`HOOK_ATTACHMENT_LABEL`], jailed to `workspace`. Images go through the same optional
/// normalizer as the user's own picks.
pub fn materialize_hook_attachments(
    attachments: &Value,
    workspace: &Path,
    normalize: Option<ImageNormalizer>,
) -> Result<Vec<FileAttachment>, AttachmentError> {
    let items = attachments
        .as_array()
        .ok_or_else(|| hook_err("Hook attachment refused: attachments must be an array".into()))?;
    if items.len() > MAX_HOOK_ATTACHMENTS {
        return Err(hook_err(format!(
            "Hook attachment refused: {} attachments exceeds the {MAX_HOOK_ATTACHMENTS} hook attachment limit",
            items.len()
        )));
    }
    let mut total = 0usize;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let bad = |why: &str| hook_err(format!("Hook attachment refused: attachments[{index}] {why}"));
        let obj = item.as_object().ok_or_else(|| bad("must be an object"))?;
        let content = obj.get("content").or_else(|| obj.get("text")).and_then(Value::as_str);
        let path = obj.get("path").and_then(Value::as_str);
        let kind = match obj.get("type").and_then(Value::as_str) {
            Some(kind @ ("text" | "file")) => kind,
            Some(other) => return Err(bad(&format!("has unsupported type {other:?} (expected \"text\" or \"file\")"))),
            None if content.is_some() && path.is_none() => "text",
            None if path.is_some() && content.is_none() => "file",
            None => return Err(bad("needs a \"type\" of \"text\" or \"file\"")),
        };
        let name = obj.get("name").and_then(Value::as_str);
        if name.is_some_and(|n| secret_path(Path::new(n))) {
            return Err(bad("is named like a secret file"));
        }
        let (bytes, source, fallback_name) = match kind {
            "text" => {
                let content = content.ok_or_else(|| bad("is type \"text\" but has no string \"content\""))?;
                if content.len() > MAX_HOOK_TEXT_BYTES {
                    return Err(bad(&format!("exceeds the {MAX_HOOK_TEXT_BYTES} byte hook text limit")));
                }
                if secret_content(content) {
                    return Err(bad("contains what looks like a credential"));
                }
                (content.as_bytes().to_vec(), AttachmentSource::Inline, HOOK_ATTACHMENT_LABEL)
            }
            _ => {
                let path = path.ok_or_else(|| bad("is type \"file\" but has no string \"path\""))?;
                let (target, bytes) = read_hook_file(workspace, path)?;
                if is_text(&bytes) && secret_content(&String::from_utf8_lossy(&bytes)) {
                    return Err(bad("contains what looks like a credential"));
                }
                let uri = url::Url::from_file_path(&target).map(|u| u.to_string()).unwrap_or_default();
                (bytes, AttachmentSource::Uri { uri }, "")
            }
        };
        total += bytes.len();
        if total > MAX_HOOK_ATTACHMENTS_TOTAL_BYTES {
            return Err(hook_err(format!(
                "Hook attachment refused: attachments exceed the {MAX_HOOK_ATTACHMENTS_TOTAL_BYTES} byte combined hook limit"
            )));
        }
        let fallback = if fallback_name.is_empty() {
            match &source {
                AttachmentSource::Uri { uri } => Path::new(uri.trim_start_matches("file://"))
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| HOOK_ATTACHMENT_LABEL.into()),
                AttachmentSource::Inline => HOOK_ATTACHMENT_LABEL.into(),
            }
        } else {
            fallback_name.to_string()
        };
        // The checked bytes ride as a data URL so `materialize_with` reuses MIME sniffing and
        // image normalization; the source still records where a file came from.
        let input = Input {
            uri: format!("data:application/octet-stream;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes)),
            source: Some(source),
            name: Some(hook_name(name, &fallback)),
            description: Some(HOOK_ATTACHMENT_LABEL.into()),
            mention: None,
        };
        out.push(materialize_with(&input, normalize, None)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_bytes_sniff_to_audio_mimes() {
        assert_eq!(detect(b"ID3\x04\x00\x00\x00\x00\x00\x00"), "audio/mpeg");
        assert_eq!(detect(b"RIFF\x24\x00\x00\x00WAVEfmt "), "audio/wav");
        assert_eq!(detect(b"OggS\x00\x02"), "audio/ogg");
        assert_eq!(detect(b"fLaC\x00\x00"), "audio/flac");
    }

    #[test]
    fn inline_audio_persists_as_tool_readable_reference() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = FileAttachment {
            data: base64::engine::general_purpose::STANDARD.encode(b"ID3fake-mp3"),
            mime: "audio/mpeg".into(),
            source: AttachmentSource::Inline,
            name: Some("song.mp3".into()),
            description: None,
            mention: None,
        };
        persist_audio_reference(&mut file, dir.path()).unwrap();
        let AttachmentSource::Uri { uri } = &file.source else { panic!("{:?}", file.source) };
        let path = url::Url::parse(uri).unwrap().to_file_path().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"ID3fake-mp3");
        assert!(path.extension().is_some_and(|e| e == "mp3"));
        // Idempotent: a second admission reuses the same file.
        persist_audio_reference(&mut file, dir.path()).unwrap();
    }

    #[test]
    fn data_urls() {
        let i = Input { uri: "data:text/plain,hello%20world".into(), source: None, name: None, description: None, mention: None };
        let a = materialize(&i, None).unwrap();
        assert_eq!(a.mime, "text/plain");
        assert_eq!(a.data, base64::engine::general_purpose::STANDARD.encode("hello world"));
        let bad = Input { uri: "data:;base64,aGk".into(), source: None, name: None, description: None, mention: None };
        assert_eq!(materialize(&bad, None).unwrap_err().message, "Invalid attachment data URL: inline attachment");
        assert_eq!(detect(b"\x89PNG\r\n\x1a\n...."), "image/png");
        assert_eq!(detect(&[0xff, 0xfe, 0x00]), "application/octet-stream");
    }

    fn hook_workspace() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rally-hook-attachments-{}-{}", std::process::id(), {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            N.fetch_add(1, Ordering::Relaxed)
        }));
        std::fs::create_dir_all(dir.join("ws/sub")).unwrap();
        std::fs::write(dir.join("ws/notes.md"), "# notes\nhello from the workspace\n").unwrap();
        std::fs::write(dir.join("outside.txt"), "outside\n").unwrap();
        dir
    }

    #[test]
    fn hook_attachments_text_and_file_are_labelled() {
        let dir = hook_workspace();
        let ws = dir.join("ws");
        let value = serde_json::json!([
            { "type": "text", "content": "remember the deploy freeze", "name": "freeze" },
            { "type": "file", "path": "notes.md" },
            { "path": "sub/../notes.md", "name": "again" },
        ]);
        let out = materialize_hook_attachments(&value, &ws, None).unwrap();
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|a| a.description.as_deref() == Some(HOOK_ATTACHMENT_LABEL)));
        assert_eq!(out[0].name.as_deref(), Some("freeze"));
        assert_eq!(out[0].mime, "text/plain");
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(&out[0].data).unwrap(), b"remember the deploy freeze");
        assert_eq!(out[1].name.as_deref(), Some("notes.md"));
        assert!(matches!(&out[1].source, AttachmentSource::Uri { uri } if uri.starts_with("file://")));
        assert_eq!(out[2].name.as_deref(), Some("again"));
        // Absent attachments (every pre-existing hook) and the alternate locations.
        assert!(hook_attachments(&serde_json::json!({ "prompt": { "text": "hi" } })).is_none());
        assert!(hook_attachments(&serde_json::json!({ "prompt": { "attachments": [] } })).is_some());
        assert!(hook_attachments(&serde_json::json!({ "attachments": [] })).is_some());
        assert!(hook_attachments(&serde_json::json!({ "hookSpecificOutput": { "attachments": [] } })).is_some());
        assert_eq!(materialize_hook_attachments(&serde_json::json!([]), &ws, None).unwrap().len(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hook_attachments_jail_escape_is_refused() {
        let dir = hook_workspace();
        let ws = dir.join("ws");
        for path in ["../outside.txt", "sub/../../outside.txt"] {
            let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": path }]), &ws, None).unwrap_err();
            assert!(err.message.contains("outside the workspace"), "{path}: {}", err.message);
        }
        let absolute = dir.join("outside.txt").display().to_string();
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": absolute }]), &ws, None).unwrap_err();
        assert!(err.message.contains("outside the workspace"), "{}", err.message);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("outside.txt"), ws.join("link.txt")).unwrap();
            let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": "link.txt" }]), &ws, None).unwrap_err();
            assert!(err.message.contains("outside the workspace"), "symlink: {}", err.message);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hook_attachments_oversize_and_secrets_are_refused() {
        let dir = hook_workspace();
        let ws = dir.join("ws");
        let big_text = "x".repeat(MAX_HOOK_TEXT_BYTES + 1);
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "text", "content": big_text }]), &ws, None).unwrap_err();
        assert!(err.message.contains("hook text limit"), "{}", err.message);
        std::fs::write(ws.join("big.bin"), vec![0u8; MAX_HOOK_FILE_BYTES + 1]).unwrap();
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": "big.bin" }]), &ws, None).unwrap_err();
        assert!(err.message.contains("hook file limit"), "{}", err.message);
        let many: Vec<Value> = (0..=MAX_HOOK_ATTACHMENTS).map(|_| serde_json::json!({ "type": "text", "content": "x" })).collect();
        let err = materialize_hook_attachments(&Value::Array(many), &ws, None).unwrap_err();
        assert!(err.message.contains("hook attachment limit"), "{}", err.message);
        // Secret by name, even inside the workspace, and by content, even inline.
        std::fs::write(ws.join(".env"), "TOKEN=abc\n").unwrap();
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": ".env" }]), &ws, None).unwrap_err();
        assert!(err.message.contains("secret file"), "{}", err.message);
        std::fs::create_dir_all(ws.join(".ssh")).unwrap();
        std::fs::write(ws.join(".ssh/config"), "Host x\n").unwrap();
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": ".ssh/config" }]), &ws, None).unwrap_err();
        assert!(err.message.contains("secret file"), "{}", err.message);
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----";
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "text", "content": key }]), &ws, None).unwrap_err();
        assert!(err.message.contains("credential"), "{}", err.message);
        assert!(!err.message.contains("abc"), "refusal must not echo the secret");
        std::fs::write(ws.join("leak.txt"), "aws AKIAIOSFODNN7EXAMPLE here\n").unwrap();
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "file", "path": "leak.txt" }]), &ws, None).unwrap_err();
        assert!(err.message.contains("credential"), "{}", err.message);
        // Malformed entries name their index; unknown types are refused, not dropped.
        let err = materialize_hook_attachments(&serde_json::json!([{ "type": "image", "path": "notes.md" }]), &ws, None).unwrap_err();
        assert!(err.message.contains("attachments[0]") && err.message.contains("unsupported type"), "{}", err.message);
        std::fs::remove_dir_all(&dir).ok();
    }

    // test/mime.test.ts: HEIC and QuickTime are told apart from MP4 by brand.
    #[test]
    fn iso_bmff_brands() {
        let ftyp = |hex: &str| (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        assert_eq!(detect(&ftyp("000000246674797068656963000000006d6966314d6950726d6961664d694842")), "image/heic");
        assert_eq!(detect(&ftyp("00000014667479707174202000000200717420200000000877696465")), "video/quicktime");
        assert_eq!(detect(&ftyp("00000018667479706d69663100000000617669666d69663100000000")), "image/avif");
    }
}
