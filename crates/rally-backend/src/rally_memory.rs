//! `/api/rally/memory/status`: is this folder the Obsidian memory vault?
//!
//! The Memory Vault vault is Rally's second long memory and stays on the
//! **control** machine. This endpoint is the read-only connection test for
//! Settings → Memory: the path exists, it is a directory, it carries an
//! `.obsidian/` folder, and how many Markdown notes it holds. It returns
//! counts only — no note names or contents — and writes nothing. Retrieval
//! and reviewed write-back go through the control proxy (remaining
//! architecture, phase 118); this check is what the GUI can verify today.

use std::path::Path;

use rally_server::{ApiError, MemoryVaultStatus};

/// Walk cap: beyond this many entries the count is reported as a floor
/// (`truncated: true`) instead of walking an unbounded tree.
const MAX_ENTRIES: u64 = 50_000;

pub fn vault_status(raw_path: &str) -> Result<MemoryVaultStatus, ApiError> {
    let path = raw_path.trim();
    if path.is_empty() {
        return Err(ApiError::invalid_request("Enter the vault folder path."));
    }
    let dir = Path::new(path);
    if !dir.is_absolute() {
        return Err(ApiError::invalid_request(format!(
            "Vault path must be an absolute path (starting with /), not “{path}”."
        )));
    }
    if !dir.exists() {
        return Ok(MemoryVaultStatus {
            path: path.to_string(),
            exists: false,
            is_vault: false,
            note_count: 0,
            truncated: false,
            message: format!("No folder at {path} on this PC."),
        });
    }
    if !dir.is_dir() {
        return Ok(MemoryVaultStatus {
            path: path.to_string(),
            exists: true,
            is_vault: false,
            note_count: 0,
            truncated: false,
            message: format!("{path} is a file, not a vault folder."),
        });
    }
    let is_vault = dir.join(".obsidian").is_dir();
    let (note_count, truncated) = count_notes(dir);
    let message = if is_vault {
        format!(
            "Obsidian vault found on this PC — {note_count}{} notes. The vault stays here; environments only reach it through the control proxy.",
            if truncated { "+" } else { "" }
        )
    } else {
        format!(
            "Folder exists ({note_count} Markdown files) but has no .obsidian folder — open it in Obsidian once to make it a vault."
        )
    };
    Ok(MemoryVaultStatus {
        path: path.to_string(),
        exists: true,
        is_vault,
        note_count,
        truncated,
        message,
    })
}

/// Count `.md` files recursively, skipping Obsidian/git internals and
/// symlinked directories (no escaping the vault through a link).
fn count_notes(dir: &Path) -> (u64, bool) {
    let mut count = 0u64;
    let mut seen = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return (count, true);
            }
            let Ok(file_type) = entry.file_type() else { continue };
            if file_type.is_dir() {
                let name = entry.file_name();
                if !matches!(name.to_str(), Some(".obsidian" | ".git" | ".trash")) {
                    stack.push(entry.path());
                }
            } else if file_type.is_file()
                && entry.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                count += 1;
            }
        }
    }
    (count, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_empty_paths_are_rejected() {
        assert_eq!(vault_status("  ").unwrap_err().status(), axum::http::StatusCode::BAD_REQUEST);
        assert_eq!(
            vault_status("relative/vault").unwrap_err().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn missing_folder_and_non_vault_are_honest() {
        let dir = tempfile::tempdir().unwrap();
        let missing = vault_status(dir.path().join("nope").to_str().unwrap()).unwrap();
        assert!(!missing.exists && !missing.is_vault && missing.note_count == 0);

        std::fs::write(dir.path().join("note.md"), "# hi").unwrap();
        let plain = vault_status(dir.path().to_str().unwrap()).unwrap();
        assert!(plain.exists && !plain.is_vault && plain.note_count == 1);
    }

    #[test]
    fn a_vault_counts_notes_and_skips_internals() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".obsidian")).unwrap();
        std::fs::create_dir_all(dir.path().join("Projects/Studio")).unwrap();
        std::fs::write(dir.path().join(".obsidian/config.md"), "x").unwrap();
        std::fs::write(dir.path().join("index.md"), "x").unwrap();
        std::fs::write(dir.path().join("Projects/Studio/plan.md"), "x").unwrap();
        std::fs::write(dir.path().join("Projects/Studio/image.png"), "x").unwrap();
        let status = vault_status(dir.path().to_str().unwrap()).unwrap();
        assert!(status.exists && status.is_vault);
        assert_eq!(status.note_count, 2);
        assert!(!status.truncated);
    }
}
