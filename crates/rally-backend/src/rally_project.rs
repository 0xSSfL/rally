//! `POST /api/rally/project`: open, create or clone a project folder on this machine.
//!
//! The spec surface has no project-create route — projects appear implicitly when a session resolves
//! its location (`rally_core::project::resolve_and_persist`) — so the GUI could not add a folder, create
//! one, clone into one, persist a name, or learn that a path was relative/missing/a file. This is that
//! missing operation, rally-owned like the import/usage extras.
//!
//! `DELETE /api/rally/project/{id}` (bottom of this file) is the inverse: it deletes the
//! project row, its worktree rows and every root thread the project owns — children cascade
//! like `DELETE /api/session/{id}` — and never touches files on disk. Ownership mirrors the
//! GUI sidebar's de-duplicated project list (archived rows excluded except the target,
//! same-folder duplicates resolved deterministically, GUI-local-only folders passed as
//! `excludeFolders` keep their threads), and the final row deletion is one transaction that
//! aborts with `409` if a thread appeared under the project during deletion.
//!
//! Rules that matter:
//!
//! * The path must be absolute. A relative path is a `400`, never resolved against the server's cwd
//!   (the session route's relative-directory `500` is the defect this avoids repeating).
//! * `existing` requires a readable directory; `create` requires an existing parent, creates exactly
//!   one folder (no `mkdir -p` surprises), and opens an already-existing folder instead of failing —
//!   reported via `directoryExisted`. A file where the folder should be is a `409`.
//! * `git init` runs only when requested; a clone runs only when a URL is given. Both are argument
//!   arrays (never a shell), time-bounded, and a clone never prompts for credentials.
//! * Identity is the existing resolve/persist: a git folder belongs to its repository root, clones of
//!   one remote share an id. Re-adding the same identity or canonical directory returns the existing
//!   row with `alreadyExists` instead of duplicating it. The one deviation: a repository with no
//!   remote and no commits yet (the usual state right after `git init`) resolves to the shared
//!   `global` id, which would make every fresh project the same row with the first one's canonical
//!   directory. Those get the directory-hash identity a non-git folder gets, so each fresh project is
//!   its own row; once it has a remote/root commit, re-adding it finds the row by canonical directory.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rally_core::bus::Bus;
use rally_server::rally_api::{ProjectCreateMode, ProjectCreateOutcome, ProjectCreateRequest};
use rally_server::ApiError;

/// A clone of a large repository on a slow link is legitimately slow; a credential prompt is not
/// (disabled below), so this only bounds a genuinely stuck transfer.
const CLONE_TIMEOUT: Duration = Duration::from_secs(180);
const INIT_TIMEOUT: Duration = Duration::from_secs(30);

fn invalid(message: impl Into<String>, field: &str) -> ApiError {
    ApiError::invalid_request(message).with_field(field)
}

/// A clone URL rally is willing to hand to git: `https`/`ssh`/`git` with a host and a repository
/// path, no whitespace/control characters, no embedded password (it would persist in `.git/config`),
/// and never option-shaped. Scp-like `git@host:path` is rejected with the `ssh://` spelling named,
/// so the accepted set is exactly the three schemes.
pub fn validate_git_url(url: &str) -> Result<(), ApiError> {
    let reject = |why: &str| {
        Err(invalid(
            format!("Invalid git URL {url:?}: {why}. Use an https://, ssh:// or git:// URL."),
            "gitUrl",
        ))
    };
    if url.is_empty() || url.starts_with('-') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return reject("it is empty, option-shaped, or contains whitespace");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return reject("it has no scheme (scp-like git@host:path is not accepted; write ssh://git@host/path)");
    };
    if !matches!(scheme, "https" | "ssh" | "git") {
        return reject("only https, ssh and git schemes are allowed");
    }
    if rest.contains(['?', '#']) {
        return reject("query strings and fragments are not part of a clone URL");
    }
    let Some((authority, path)) = rest.split_once('/') else {
        return reject("it names no repository path");
    };
    if path.trim_matches('/').is_empty() {
        return reject("it names no repository path");
    }
    // Authority is [user@]host[:port]. A password in userinfo would be stored by git; refuse it.
    let host_port = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => {
            if userinfo.contains(':') {
                return reject("it embeds a password; use a credential helper or SSH key instead");
            }
            host_port
        }
        None => authority,
    };
    let host = host_port.rsplit_once(':').map_or(host_port, |(host, _port)| host);
    if host.is_empty() || host.starts_with('-') {
        return reject("it names no host");
    }
    Ok(())
}

/// The requested name, trimmed; blank means "keep whatever the project already has".
fn clean_name(name: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(name) = name else { return Ok(None) };
    let name = name.trim().to_string();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().count() > 200 || name.chars().any(|c| c.is_control()) {
        return Err(invalid("Project name must be at most 200 characters with no control characters.", "name"));
    }
    Ok(Some(name))
}

/// `path` must be a readable directory; the error says which of those it is not.
fn require_readable_directory(path: &Path) -> Result<(), ApiError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(invalid(
                format!("Project path is not a directory: {}", path.display()),
                "path",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::file_not_found_message(
                path.display().to_string(),
                format!("Project folder does not exist: {}", path.display()),
            ));
        }
        Err(e) => {
            return Err(ApiError::forbidden(format!(
                "Project folder cannot be accessed: {} ({e})",
                path.display()
            )));
        }
    }
    // Metadata can succeed where listing cannot (execute without read); a project the server cannot
    // list is not usable, so say so now instead of at first file search.
    std::fs::read_dir(path).map(|_| ()).map_err(|e| {
        ApiError::forbidden(format!("Project folder is not readable: {} ({e})", path.display()))
    })
}

fn is_empty_directory(path: &Path) -> bool {
    std::fs::read_dir(path).map(|mut entries| entries.next().is_none()).unwrap_or(false)
}

/// Run git with an argument array, no shell, no credential prompt, bounded time. Failure carries
/// git's own stderr (truncated) because that is the actionable part ("Repository not found", …).
async fn run_git(args: &[&str], timeout: Duration, what: &str) -> Result<(), ApiError> {
    let mut command = tokio::process::Command::new(rally_git::process::git_executable());
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    let output = match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => {
            return Err(ApiError::command_execution(
                "git",
                format!("Could not run git to {what}: {e}"),
            ));
        }
        Err(_) => {
            return Err(ApiError::command_execution(
                "git",
                format!("Timed out after {}s trying to {what}.", timeout.as_secs()),
            ));
        }
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail: String = stderr.trim().chars().take(500).collect();
    Err(ApiError::command_execution(
        "git",
        if detail.is_empty() {
            format!("git failed to {what} (exit {}).", output.status.code().unwrap_or(-1))
        } else {
            format!("git failed to {what}: {detail}")
        },
    ))
}

/// Open/create/clone the folder, persist the project, persist the name. See the module docs.
pub async fn create(bus: &Bus, request: ProjectCreateRequest) -> Result<ProjectCreateOutcome, ApiError> {
    let name = clean_name(request.name)?;
    let raw_path = request.path.trim();
    if raw_path.is_empty() {
        return Err(invalid("Project path is required: enter the full path to the folder.", "path"));
    }
    let path = PathBuf::from(raw_path);
    if !path.is_absolute() {
        return Err(invalid(
            format!("Project path must be an absolute path, not {raw_path:?}."),
            "path",
        ));
    }
    let git_url = request.git_url.map(|url| url.trim().to_string()).filter(|url| !url.is_empty());
    if let Some(url) = &git_url {
        validate_git_url(url)?;
        if request.mode == ProjectCreateMode::Existing {
            return Err(invalid(
                "A git URL clones into a new folder; use create mode to clone, or clear the URL to open the existing folder.",
                "gitUrl",
            ));
        }
    }

    let mut directory_existed = false;
    let mut created_directory = false;
    match request.mode {
        ProjectCreateMode::Existing => {
            require_readable_directory(&path)?;
            directory_existed = true;
        }
        ProjectCreateMode::Create => {
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    // Create-or-open: the folder is already there. Open it as-is (and say so);
                    // cloning into it is only possible while it is still empty.
                    require_readable_directory(&path)?;
                    if git_url.is_some() && !is_empty_directory(&path) {
                        return Err(ApiError::conflict(
                            format!(
                                "Cannot clone into {}: the folder already exists and is not empty.",
                                path.display()
                            ),
                            Some(path.display().to_string()),
                        ));
                    }
                    directory_existed = true;
                }
                Ok(_) => {
                    return Err(ApiError::conflict(
                        format!("A file already exists at {}; choose a different folder.", path.display()),
                        Some(path.display().to_string()),
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let parent = path.parent().ok_or_else(|| {
                        invalid(format!("Project path has no parent folder: {}", path.display()), "path")
                    })?;
                    match std::fs::metadata(parent) {
                        Ok(meta) if meta.is_dir() => {}
                        Ok(_) => {
                            return Err(invalid(
                                format!("Parent path is not a directory: {}", parent.display()),
                                "path",
                            ));
                        }
                        Err(_) => {
                            return Err(invalid(
                                format!(
                                    "Parent folder does not exist: {}. Create it first, or choose a folder inside an existing parent.",
                                    parent.display()
                                ),
                                "path",
                            ));
                        }
                    }
                    if git_url.is_none() {
                        std::fs::create_dir(&path).map_err(|e| {
                            if e.kind() == std::io::ErrorKind::PermissionDenied {
                                ApiError::forbidden(format!(
                                    "Cannot create the project folder {}: {e}",
                                    path.display()
                                ))
                            } else {
                                ApiError::unknown_with_message(format!(
                                    "Cannot create the project folder {}: {e}",
                                    path.display()
                                ))
                            }
                        })?;
                        created_directory = true;
                    }
                    // With a URL, git clone creates the folder itself below.
                }
                Err(e) => {
                    return Err(ApiError::forbidden(format!(
                        "Project folder cannot be accessed: {} ({e})",
                        path.display()
                    )));
                }
            }
        }
    }

    if let Some(url) = &git_url {
        // `--` ends option parsing: the URL and path can never be read as git flags.
        run_git(&["clone", "--quiet", "--", url, &path.display().to_string()], CLONE_TIMEOUT, "clone the repository")
            .await?;
        // Cloned into it counts as created even when an empty folder was
        // already there (`directory_existed` carries that half).
        created_directory = true;
    } else if request.git_init && !path.join(".git").exists() {
        run_git(&["init", "--quiet", "--", &path.display().to_string()], INIT_TIMEOUT, "initialise the repository")
            .await?;
    }
    require_readable_directory(&path)?;

    let directory = rally_util::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let mut resolved = rally_core::project::resolve(&directory).await;
    if resolved.id == rally_core::project::GLOBAL {
        // No remote, no root commit, no cached id: identity would be the shared `global` row.
        // Give it the directory identity instead (see module docs).
        resolved.id = rally_util::hash::fast(format!("directory:{}", resolved.canonical.display()));
    }

    // Dedupe before persisting: same identity (a second clone of a known remote, a subfolder of a
    // known repository) wins over same canonical directory (identity changed since the row was
    // written) — when both exist as different rows, the identity row is the project.
    let rows = rally_core::project::list(bus, true)
        .map_err(|e| ApiError::unknown_with_message(format!("Could not read projects: {e}")))?;
    let canonical = resolved.canonical.display().to_string();
    let existing = rows
        .iter()
        .find(|row| row.get("id").and_then(|v| v.as_str()) == Some(resolved.id.as_str()))
        .or_else(|| {
            rows.iter()
                .find(|row| row.get("canonical").and_then(|v| v.as_str()) == Some(canonical.as_str()))
        });
    let already_exists = existing.is_some();
    let project_id = existing
        .and_then(|row| row.get("id").and_then(|v| v.as_str()))
        .unwrap_or(&resolved.id)
        .to_string();
    // Persist under the surviving id even on a dedupe hit: it refreshes the
    // vcs marker (a plain folder that has since been `git init`-ed), records
    // this checkout as a known worktree directory, and unarchives the row —
    // the same refresh resolving a session location performs. It never
    // moves the canonical directory while that directory still exists.
    let mut to_persist = resolved.clone();
    to_persist.id = project_id.clone();
    rally_core::project::persist(bus, &to_persist)
        .map_err(|e| ApiError::unknown_with_message(format!("Could not save the project: {e}")))?;

    if let Some(name) = &name {
        let now = crate::util::now_ms();
        bus.db()
            .with(|c| {
                c.execute(
                    "UPDATE project SET name = ?, time_updated = ?, time_archived = NULL WHERE id = ?",
                    rusqlite::params![name, now, project_id],
                )
            })
            .map_err(|e| ApiError::unknown_with_message(format!("Could not save the project name: {e}")))?;
    }

    let project = rally_core::project::get(bus, &project_id)
        .map_err(|e| ApiError::unknown_with_message(format!("Could not read the saved project: {e}")))?
        .ok_or_else(|| ApiError::unknown_with_message("The project was saved but could not be read back."))?;
    bus.publish("project.updated", project.clone(), None);

    Ok(ProjectCreateOutcome {
        project,
        already_exists,
        directory_existed,
        created_directory,
        directory: directory.display().to_string(),
    })
}

// ---------------------------------------------------------------------------
// Delete (`DELETE /api/rally/project/{id}`)
// ---------------------------------------------------------------------------

/// One `session_v2` row, as much of it as ownership needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub project_id: String,
    pub directory: String,
    pub parent_id: Option<String>,
}

/// One `project` row, as much of it as ownership de-duplication needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRow {
    pub id: String,
    pub canonical: String,
    pub updated: i64,
    pub archived: bool,
}

/// Sentinel id prefix for a GUI-local-only project folder (no server row).
/// A NUL can never appear in a stored project id, so it cannot collide.
const LOCAL_FOLDER_PREFIX: &str = "\0local-folder:";

/// Path spelling for containment checks: separators unified, trailing
/// separators dropped (the root `/` keeps its one slash).
fn normalized_path(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if trimmed.is_empty() && unified.starts_with('/') { "/".to_string() } else { trimmed.to_string() }
}

/// Folder identity for de-duplication, mirroring the GUI's `projectPathKey`
/// exactly: trimmed, trailing separators dropped, case folded only for
/// Windows-shaped paths (`C:\…`, UNC) where the filesystem is
/// case-insensitive. `/home/me/App` and `/home/me/app` stay distinct.
fn path_key(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    let bytes = trimmed.as_bytes();
    let windows_shaped = (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || trimmed.starts_with("\\\\");
    if windows_shaped { trimmed.to_lowercase() } else { trimmed.to_string() }
}

/// Does `root` contain `directory` (itself or a folder under it)?
fn contains_directory(root: &str, directory: &str) -> bool {
    let root = normalized_path(root);
    let directory = normalized_path(directory);
    if root.is_empty() || directory.is_empty() {
        return false;
    }
    directory == root || root == "/" || directory.starts_with(&format!("{root}/"))
}

/// The ownership set for a delete: the same rows the GUI sidebar attributes
/// threads to, in the same order. The GUI lists `dedupeProjects(server +
/// local)` where the server list excludes archived rows, so:
///
/// * server-archived rows are excluded — except the target itself, which
///   must stay deletable and keep owning its threads when no visible row
///   shares its folder;
/// * same-folder duplicates collapse to one winner: a non-`global` row
///   beats the shared `global` identity, a visible row beats the archived
///   target, then the most recently updated wins, then first-seen (the
///   GUI's stable order) — never an arbitrary tie-break;
/// * `exclude_folders` (GUI-local-only projects, which the GUI appends
///   after the server rows and which lose same-folder de-duplication to
///   them) join as sentinel owners, so a thread inside a local project
///   nested in the target is the local project's, exactly as the confirm
///   dialog counted it, and is never deleted with the target.
///
/// Returns `(id, canonical)` pairs; local folders carry a sentinel id.
pub fn ownership_projects(
    rows: &[ProjectRow],
    target: &str,
    exclude_folders: &[String],
) -> Vec<(String, String)> {
    // (rank, updated) — higher wins; equal keeps the first-seen row.
    let rank = |row: &ProjectRow| {
        (
            u8::from(row.id != rally_core::project::GLOBAL),
            u8::from(!row.archived),
        )
    };
    let mut winners: Vec<(String, ProjectRow)> = Vec::new();
    for row in rows.iter().filter(|row| !row.archived || row.id == target) {
        let key = path_key(&row.canonical);
        match winners.iter_mut().find(|(existing, _)| *existing == key) {
            None => winners.push((key, row.clone())),
            Some((_, current)) => {
                if (rank(row), row.updated) > (rank(current), current.updated) {
                    *current = row.clone();
                }
            }
        }
    }
    let mut projects: Vec<(String, String)> =
        winners.into_iter().map(|(_, row)| (row.id, row.canonical)).collect();
    for folder in exclude_folders {
        // A local folder the server already knows loses de-duplication in
        // the GUI (server rank beats local), so it must not shadow the
        // server row here either.
        if projects.iter().any(|(_, canonical)| path_key(canonical) == path_key(folder)) {
            continue;
        }
        projects.push((format!("{LOCAL_FOLDER_PREFIX}{folder}"), folder.clone()));
    }
    projects
}

/// Which project owns one session, mirroring the GUI sidebar exactly: the
/// project whose folder most specifically contains the session's directory
/// wins (a fresh git project's sessions resolve to `global` until it has a
/// remote/root commit, and a second clone shares its remote's id), else the
/// project id recorded on the session. Equal-length containing folders keep
/// the first in list order, like the GUI's stable sort. `projects` is
/// `(id, canonical)` from [`ownership_projects`].
pub fn owning_project<'a>(
    projects: &'a [(String, String)],
    project_id: &str,
    directory: &str,
) -> Option<&'a str> {
    let mut best: Option<(&str, usize)> = None;
    for (id, canonical) in projects {
        if !contains_directory(canonical, directory) {
            continue;
        }
        let length = normalized_path(canonical).len();
        if best.is_none_or(|(_, best_length)| length > best_length) {
            best = Some((id.as_str(), length));
        }
    }
    match best {
        Some((id, _)) => Some(id),
        None => projects.iter().find(|(id, _)| id == project_id).map(|(id, _)| id.as_str()),
    }
}

/// The root threads `target` owns. A root is a session with no parent in the
/// list (orphan children count, so they are never silently kept); children
/// with a listed parent cascade through `Engine::remove_session` and are
/// not listed separately.
pub fn owned_root_sessions(
    projects: &[(String, String)],
    sessions: &[SessionRow],
    target: &str,
) -> Vec<String> {
    let ids: std::collections::HashSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    sessions
        .iter()
        .filter(|session| match &session.parent_id {
            Some(parent) => !ids.contains(parent.as_str()),
            None => true,
        })
        .filter(|session| owning_project(projects, &session.project_id, &session.directory) == Some(target))
        .map(|session| session.id.clone())
        .collect()
}

/// Sessions recorded under `target` that survive its deletion, and the
/// project each must be re-recorded under. `session_v2.project_id` cascades
/// on project delete, so a thread the sidebar attributes to another project
/// (its folder is inside that project, whatever id was recorded) would be
/// silently deleted with the row unless it is reassigned first. Threads
/// owned by a GUI-local-only folder or with no known owner fall back to
/// `global`, like a fresh folder does — the local project has no server
/// row to record them under, and folder containment still attributes them
/// to it in the sidebar.
pub fn surviving_reassignments(
    projects: &[(String, String)],
    sessions: &[SessionRow],
    target: &str,
    deleted_roots: &[String],
) -> Vec<(String, String)> {
    let deleted: std::collections::HashSet<&str> =
        deleted_roots.iter().map(String::as_str).collect();
    // Children of deleted roots cascade with them; they need no reassignment.
    let mut gone: std::collections::HashSet<&str> = deleted.clone();
    loop {
        let before = gone.len();
        for session in sessions {
            if let Some(parent) = &session.parent_id
                && gone.contains(parent.as_str())
            {
                gone.insert(session.id.as_str());
            }
        }
        if gone.len() == before {
            break;
        }
    }
    sessions
        .iter()
        .filter(|session| session.project_id == target && !gone.contains(session.id.as_str()))
        .map(|session| {
            let owner = owning_project(projects, &session.project_id, &session.directory)
                .filter(|owner| *owner != target && !owner.starts_with(LOCAL_FOLDER_PREFIX))
                .unwrap_or(rally_core::project::GLOBAL);
            (session.id.clone(), owner.to_string())
        })
        .collect()
}

/// Validate the caller's local-only folders: bounded count/length, absolute
/// paths only (a relative folder could shadow or spare the wrong threads).
fn validate_exclude_folders(folders: &[String]) -> Result<Vec<String>, ApiError> {
    if folders.len() > 256 {
        return Err(invalid("Too many excludeFolders: at most 256 local project folders.", "excludeFolders"));
    }
    let mut cleaned = Vec::new();
    for folder in folders {
        let folder = folder.trim();
        if folder.is_empty() || folder.chars().count() > 4096 || folder.chars().any(|c| c.is_control()) {
            return Err(invalid(
                format!("Invalid excludeFolders entry {folder:?}: expected an absolute folder path."),
                "excludeFolders",
            ));
        }
        let bytes = folder.as_bytes();
        let windows_absolute = (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
            || folder.starts_with("\\\\");
        if !Path::new(folder).is_absolute() && !windows_absolute {
            return Err(invalid(
                format!("excludeFolders entries must be absolute paths, not {folder:?}."),
                "excludeFolders",
            ));
        }
        if !cleaned.iter().any(|existing: &String| path_key(existing) == path_key(folder)) {
            cleaned.push(folder.to_string());
        }
    }
    Ok(cleaned)
}

/// Why the final, transactional step of a delete did not commit.
#[derive(Debug)]
enum FinalizeError {
    /// A thread appeared under the target while its threads were being
    /// deleted. Nothing in the final step was applied; the message says
    /// how many threads were already deleted so the caller can retry
    /// honestly instead of the new thread cascade-dying silently.
    Raced(String),
    Defect(anyhow::Error),
}

/// The final step of a project delete, as one `BEGIN IMMEDIATE`
/// transaction: re-check for threads recorded under the target that the
/// snapshot did not account for (created during the removal loop — the
/// project row's FK cascade would otherwise kill them silently), then
/// re-record survivors, preserve saved permission approvals and known
/// directories under a surviving same-folder duplicate when there is one,
/// and delete the worktree/project-directory/permission/project rows.
/// Any failure rolls the whole step back: the project row stays, so the
/// caller can retry and only the remaining threads are recounted.
///
/// Saved approvals are never moved to `global`: that would widen an
/// approval granted for one folder to every folder sharing the global
/// identity. With no same-folder survivor they are removed with the
/// project, which the confirm dialog discloses.
fn finalize_delete(
    db: &rally_storage::Database,
    target: &str,
    reassignments: &[(String, String)],
    duplicate_winner: Option<&str>,
    deleted_threads: u64,
    now: i64,
) -> Result<(), FinalizeError> {
    let accounted: std::collections::HashSet<&str> =
        reassignments.iter().map(|(id, _)| id.as_str()).collect();
    let outcome = db.immediate(|c| -> anyhow::Result<Result<(), String>> {
        // Race re-check, inside the transaction so no writer can slip a
        // session in between the check and the project-row delete.
        let mut stmt = c.prepare("SELECT id FROM session_v2 WHERE project_id = ?")?;
        let recorded = stmt
            .query_map([target], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let newcomers = recorded.iter().filter(|id| !accounted.contains(id.as_str())).count();
        if newcomers > 0 {
            return Ok(Err(format!(
                "The project was not deleted: {newcomers} thread{} appeared under it while \
                 deleting ({deleted_threads} thread{} already deleted before that). Nothing \
                 else was removed — try again and the new thread{} will be counted then.",
                if newcomers == 1 { "" } else { "s" },
                if deleted_threads == 1 { " was" } else { "s were" },
                if newcomers == 1 { "" } else { "s" },
            )));
        }
        // Re-record surviving threads under their owning project before
        // the row goes: `session_v2.project_id` cascades on delete.
        if reassignments.iter().any(|(_, owner)| owner == rally_core::project::GLOBAL) {
            // Archived, so the placeholder never lists as a project.
            c.execute(
                "INSERT INTO project (id, worktree, sandboxes, time_created, time_updated, time_archived) \
                 VALUES (?1, '/', '[]', ?2, ?2, ?2) ON CONFLICT(id) DO NOTHING",
                rusqlite::params![rally_core::project::GLOBAL, now],
            )?;
        }
        for (session_id, owner) in reassignments {
            c.execute(
                "UPDATE session_v2 SET project_id = ? WHERE id = ?",
                rusqlite::params![owner, session_id],
            )?;
        }
        // Preserve what a surviving same-folder duplicate legitimately
        // inherits: saved approvals, known directories, worktree rows.
        // `permission`/`project_directory` may be absent on a database
        // that predates them; only touch tables that exist.
        let table_exists = |name: &str| -> rusqlite::Result<bool> {
            c.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
                [name],
                |r| r.get::<_, i64>(0),
            )
            .map(|count| count > 0)
        };
        if let Some(winner) = duplicate_winner {
            if table_exists("permission")? {
                c.execute(
                    "UPDATE permission SET project_id = ?1 WHERE project_id = ?2 AND NOT EXISTS \
                     (SELECT 1 FROM permission kept WHERE kept.project_id = ?1 \
                      AND kept.action = permission.action AND kept.resource = permission.resource)",
                    rusqlite::params![winner, target],
                )?;
            }
            if table_exists("project_directory")? {
                c.execute(
                    "INSERT OR IGNORE INTO project_directory \
                     (project_id, directory, type, strategy, time_created) \
                     SELECT ?1, directory, type, strategy, time_created \
                     FROM project_directory WHERE project_id = ?2",
                    rusqlite::params![winner, target],
                )?;
            }
            c.execute(
                "INSERT OR IGNORE INTO worktree (project_id, directory, strategy, time_created) \
                 SELECT ?1, directory, strategy, time_created FROM worktree WHERE project_id = ?2",
                rusqlite::params![winner, target],
            )?;
        }
        // Explicit deletes instead of relying on FK cascade, so nothing
        // disappears that this step did not account for.
        if table_exists("permission")? {
            c.execute("DELETE FROM permission WHERE project_id = ?", [target])?;
        }
        if table_exists("project_directory")? {
            c.execute("DELETE FROM project_directory WHERE project_id = ?", [target])?;
        }
        c.execute("DELETE FROM worktree WHERE project_id = ?", [target])?;
        c.execute("DELETE FROM project WHERE id = ?", [target])?;
        Ok(Ok(()))
    });
    match outcome {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => Err(FinalizeError::Raced(message)),
        Err(e) => Err(FinalizeError::Defect(e)),
    }
}

/// Delete a project and every thread it owns. Files on disk are never
/// touched — only session aggregates, the worktree rows and the project row.
///
/// Order matters: threads go first (each through the same removal as
/// `DELETE /api/session/{id}`, so running turns are interrupted and children
/// cascade), the project row last, in one transaction that re-checks for
/// threads created during the removal (see [`finalize_delete`]). A failure
/// midway keeps the project row, so the caller can retry and only the
/// remaining threads are recounted. `project.updated` is published at the
/// end so open GUIs refresh.
pub async fn delete(
    engine: &crate::engine::Engine,
    id: &str,
    request: rally_server::ProjectDeleteRequest,
) -> Result<rally_server::ProjectDeleteOutcome, ApiError> {
    if id == rally_core::project::GLOBAL {
        return Err(invalid(
            "The global project cannot be deleted: it is the shared identity for folders \
             without their own project yet. Archive it in the sidebar instead, or delete \
             the individual threads.",
            "id",
        ));
    }
    let exclude_folders = validate_exclude_folders(&request.exclude_folders)?;
    let bus = &engine.app.bus;
    // Archived rows included: an archived project must still be deletable.
    // Ownership de-duplication then mirrors the GUI list (see
    // `ownership_projects`), so the threads deleted are the threads the
    // confirm dialog counted.
    let projects = rally_core::project::list(bus, true).map_err(crate::util::defect)?;
    let Some(target) = projects.iter().find(|p| p["id"].as_str() == Some(id)).cloned() else {
        return Err(ApiError::project_not_found(id));
    };
    let rows: Vec<ProjectRow> = projects
        .iter()
        .filter_map(|p| {
            Some(ProjectRow {
                id: p["id"].as_str()?.to_string(),
                canonical: p["canonical"].as_str()?.to_string(),
                updated: p["time"]["updated"].as_i64().unwrap_or(0),
                archived: p["time"].get("archived").is_some_and(|v| !v.is_null()),
            })
        })
        .collect();
    let known = ownership_projects(&rows, id, &exclude_folders);
    // A surviving row for the target's own folder inherits its saved
    // approvals/directories (see `finalize_delete`).
    let target_folder = target["canonical"].as_str().unwrap_or_default();
    let duplicate_winner = known
        .iter()
        .find(|(owner, canonical)| {
            owner != id
                && !owner.starts_with(LOCAL_FOLDER_PREFIX)
                && path_key(canonical) == path_key(target_folder)
        })
        .map(|(owner, _)| owner.clone());
    let sessions: Vec<SessionRow> = engine
        .app
        .db
        .with(|c| {
            let mut stmt = c.prepare("SELECT id, project_id, directory, parent_id FROM session_v2")?;
            let rows = stmt.query_map([], |r| {
                Ok(SessionRow {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    directory: r.get(2)?,
                    parent_id: r.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(crate::util::defect)?;
    let roots = owned_root_sessions(&known, &sessions, id);
    let reassignments = surviving_reassignments(&known, &sessions, id, &roots);
    let mut deleted = 0u64;
    for root in &roots {
        engine.remove_session(root).await?;
        deleted += 1;
    }
    let now = rally_schema::id::now_ms() as i64;
    finalize_delete(
        &engine.app.db,
        id,
        &reassignments,
        duplicate_winner.as_deref(),
        deleted,
        now,
    )
    .map_err(|error| match error {
        FinalizeError::Raced(message) => ApiError::conflict(message, Some(id.to_string())),
        FinalizeError::Defect(e) => crate::util::defect(e),
    })?;
    bus.publish("project.updated", target, None);
    Ok(rally_server::ProjectDeleteOutcome { deleted_sessions: deleted })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_server::rally_api::ProjectCreateMode::{Create, Existing};

    fn bus() -> Bus {
        Bus::new(rally_storage::Database::memory().unwrap())
    }

    fn request(path: &Path, mode: ProjectCreateMode) -> ProjectCreateRequest {
        ProjectCreateRequest { name: None, path: path.display().to_string(), mode, git_init: false, git_url: None }
    }

    fn status(error: &ApiError) -> u16 {
        error.status().as_u16()
    }

    fn message(error: &ApiError) -> String {
        match error {
            ApiError::Typed { body, .. } => body["message"].as_str().unwrap_or_default().to_string(),
            other => other.to_string(),
        }
    }

    #[tokio::test]
    async fn relative_and_empty_paths_are_400_never_resolved_against_cwd() {
        let bus = bus();
        for path in ["relative/dir", "./here", "", "   "] {
            let error = create(
                &bus,
                ProjectCreateRequest { name: None, path: path.into(), mode: Existing, git_init: false, git_url: None },
            )
            .await
            .unwrap_err();
            assert_eq!(status(&error), 400, "{path:?}");
            assert_eq!(error.tag(), Some("InvalidRequestError"));
        }
    }

    #[tokio::test]
    async fn existing_mode_requires_a_readable_directory() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        let error = create(&bus, request(&missing, Existing)).await.unwrap_err();
        assert_eq!(status(&error), 404);
        assert!(message(&error).contains("does not exist"), "{}", message(&error));

        let file = dir.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        let error = create(&bus, request(&file, Existing)).await.unwrap_err();
        assert_eq!(status(&error), 400);
        assert!(message(&error).contains("not a directory"), "{}", message(&error));
    }

    #[tokio::test]
    async fn existing_folder_registers_once_and_persists_the_name() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("app");
        std::fs::create_dir(&folder).unwrap();

        let mut first = request(&folder, Existing);
        first.name = Some("  My App  ".into());
        let outcome = create(&bus, first).await.unwrap();
        assert!(!outcome.already_exists);
        assert!(outcome.directory_existed);
        assert!(!outcome.created_directory);
        assert_eq!(outcome.project["name"], "My App");
        assert_eq!(
            outcome.project["canonical"].as_str().unwrap(),
            rally_util::fs::canonicalize(&folder).unwrap().display().to_string()
        );
        assert_eq!(outcome.directory, outcome.project["canonical"].as_str().unwrap());

        // Re-adding the same folder (even spelled with a trailing slash) returns the same row.
        let mut again = request(&folder, Existing);
        again.path = format!("{}/", folder.display());
        let outcome2 = create(&bus, again).await.unwrap();
        assert!(outcome2.already_exists);
        assert_eq!(outcome2.project["id"], outcome.project["id"]);
        assert_eq!(outcome2.project["name"], "My App", "blank name keeps the persisted one");
        assert_eq!(rally_core::project::list(&bus, false).unwrap().len(), 1);

        // A name on re-add renames.
        let mut rename = request(&folder, Existing);
        rename.name = Some("Renamed".into());
        assert_eq!(create(&bus, rename).await.unwrap().project["name"], "Renamed");
    }

    #[tokio::test]
    async fn create_mode_creates_one_folder_and_then_opens_it() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("fresh");
        let mut req = request(&folder, Create);
        req.name = Some("Fresh".into());
        let outcome = create(&bus, req).await.unwrap();
        assert!(folder.is_dir());
        assert!(outcome.created_directory);
        assert!(!outcome.directory_existed);
        assert!(!outcome.already_exists);
        assert_eq!(outcome.project["name"], "Fresh");

        let outcome = create(&bus, request(&folder, Create)).await.unwrap();
        assert!(outcome.directory_existed, "existing folder is opened, not an error");
        assert!(!outcome.created_directory);
        assert!(outcome.already_exists);
    }

    #[tokio::test]
    async fn create_mode_validates_parent_and_file_conflicts() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();

        let orphan = dir.path().join("missing-parent").join("app");
        let error = create(&bus, request(&orphan, Create)).await.unwrap_err();
        assert_eq!(status(&error), 400);
        assert!(message(&error).contains("Parent folder does not exist"), "{}", message(&error));
        assert!(!orphan.exists(), "no mkdir -p");

        let file = dir.path().join("taken");
        std::fs::write(&file, "x").unwrap();
        let error = create(&bus, request(&file, Create)).await.unwrap_err();
        assert_eq!(status(&error), 409);
        assert_eq!(error.tag(), Some("ConflictError"));
    }

    #[tokio::test]
    async fn git_init_only_when_requested_and_fresh_repos_are_distinct_projects() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();

        let plain = dir.path().join("plain");
        create(&bus, request(&plain, Create)).await.unwrap();
        assert!(!plain.join(".git").exists(), "no init without the flag");

        let mut outcomes = Vec::new();
        for name in ["one", "two"] {
            let folder = dir.path().join(name);
            let mut req = request(&folder, Create);
            req.git_init = true;
            let outcome = create(&bus, req).await.unwrap();
            assert!(folder.join(".git").is_dir(), "git init ran for {name}");
            assert_eq!(outcome.project["vcs"], "git");
            assert_ne!(outcome.project["id"], "global", "fresh repos must not share the global row");
            assert_eq!(
                outcome.project["canonical"].as_str().unwrap(),
                rally_util::fs::canonicalize(&folder).unwrap().display().to_string()
            );
            outcomes.push(outcome);
        }
        assert_ne!(outcomes[0].project["id"], outcomes[1].project["id"]);
        assert_eq!(rally_core::project::list(&bus, false).unwrap().len(), 3);
    }

    #[tokio::test]
    async fn re_adding_with_git_init_refreshes_the_vcs_marker() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("app");
        std::fs::create_dir(&folder).unwrap();
        let plain = create(&bus, request(&folder, Existing)).await.unwrap();
        assert!(plain.project.get("vcs").is_none(), "plain folder: {plain:?}");

        let mut req = request(&folder, Existing);
        req.git_init = true;
        let outcome = create(&bus, req).await.unwrap();
        assert!(folder.join(".git").is_dir());
        assert!(outcome.already_exists, "same folder, not a second row");
        assert_eq!(outcome.project["id"], plain.project["id"]);
        assert_eq!(outcome.project["vcs"], "git", "dedupe hit still refreshes vcs");
        assert_eq!(rally_core::project::list(&bus, false).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_subfolder_belongs_to_its_repository_root() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let mut req = request(&repo, Create);
        req.git_init = true;
        let root = create(&bus, req).await.unwrap();

        let sub = repo.join("crates").join("app");
        std::fs::create_dir_all(&sub).unwrap();
        let outcome = create(&bus, request(&sub, Existing)).await.unwrap();
        assert!(outcome.already_exists, "same repository identity");
        assert_eq!(outcome.project["id"], root.project["id"]);
        assert_eq!(
            outcome.directory,
            rally_util::fs::canonicalize(&sub).unwrap().display().to_string(),
            "the asked-for folder is reported for session scoping"
        );
    }

    #[test]
    fn git_urls_are_scheme_allowlisted_and_never_option_shaped() {
        for ok in [
            "https://github.com/you/app.git",
            "ssh://git@github.com/you/app.git",
            "git://github.com/you/app.git",
            "https://github.com:8443/you/app",
        ] {
            assert!(validate_git_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "file:///tmp/repo",
            "ext::sh -c evil",
            "ftp://host/repo",
            "git@github.com:you/app.git",
            "-oProxyCommand=evil",
            "https://user:secret@github.com/you/app.git",
            "https://github.com/",
            "https:///you/app",
            "https://github.com/you/app.git?x=1",
            "https://github.com/you/app .git",
            "",
        ] {
            let error = validate_git_url(bad).unwrap_err();
            assert_eq!(status(&error), 400, "{bad}");
        }
    }

    #[tokio::test]
    async fn clone_url_requires_create_mode_and_an_empty_target() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("app");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("keep.txt"), "x").unwrap();

        let mut req = request(&folder, Existing);
        req.git_url = Some("https://github.com/you/app.git".into());
        let error = create(&bus, req).await.unwrap_err();
        assert_eq!(status(&error), 400);

        let mut req = request(&folder, Create);
        req.git_url = Some("https://github.com/you/app.git".into());
        let error = create(&bus, req).await.unwrap_err();
        assert_eq!(status(&error), 409, "never clone over existing content");
        assert!(folder.join("keep.txt").exists());
    }

    #[tokio::test]
    async fn a_failed_clone_is_an_honest_error_not_a_project() {
        let bus = bus();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("clone");
        let mut req = request(&folder, Create);
        // Port 9 (discard) on loopback: connection refused immediately, no external network.
        req.git_url = Some("git://127.0.0.1:9/you/app.git".into());
        let error = create(&bus, req).await.unwrap_err();
        assert_eq!(status(&error), 500);
        assert!(message(&error).contains("clone"), "{}", message(&error));
        assert!(rally_core::project::list(&bus, false).unwrap().is_empty());
    }

    /// Clone success over `git://` against a local `git daemon` — the only allowlisted scheme that
    /// can be served from a temp dir without credentials or external network.
    #[tokio::test]
    async fn cloning_a_repository_creates_and_registers_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").args(args).current_dir(cwd).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&source, &["init", "-q"]);
        git(&source, &["-c", "user.name=test", "-c", "user.email=test@example.com", "commit", "-q", "--allow-empty", "-m", "root"]);

        // Pick a free port, then hand it to the daemon.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut daemon = std::process::Command::new("git")
            .args([
                "daemon",
                "--export-all",
                "--reuseaddr",
                &format!("--base-path={}", dir.path().display()),
                &format!("--port={port}"),
                "--listen=127.0.0.1",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Wait for the daemon to accept (bounded; a dead daemon fails the clone assertion below).
        for _ in 0..50 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let bus = bus();
        let target = dir.path().join("cloned");
        let mut req = request(&target, Create);
        req.name = Some("Cloned".into());
        req.git_url = Some(format!("git://127.0.0.1:{port}/source"));
        let result = create(&bus, req).await;

        // A second clone of the same remote, into an already-existing empty
        // folder, dedupes to the same project row; `directory` still names
        // the folder that was asked for, so sessions can scope to it.
        let second = dir.path().join("second-clone");
        std::fs::create_dir(&second).unwrap();
        let mut req = request(&second, Create);
        req.git_url = Some(format!("git://127.0.0.1:{port}/source"));
        let second_result = create(&bus, req).await;
        let _ = daemon.kill();
        let _ = daemon.wait();

        let outcome = result.unwrap();
        let second_outcome = second_result.unwrap();
        assert!(second.join(".git").is_dir());
        assert!(second_outcome.directory_existed);
        assert!(second_outcome.created_directory, "cloned into the empty folder");
        assert!(second_outcome.already_exists, "same remote identity");
        assert_eq!(second_outcome.project["id"], outcome.project["id"]);
        assert_eq!(
            second_outcome.directory,
            rally_util::fs::canonicalize(&second).unwrap().display().to_string()
        );
        assert_eq!(second_outcome.project["canonical"], outcome.project["canonical"]);
        assert!(target.join(".git").is_dir());
        assert!(outcome.created_directory);
        assert_eq!(outcome.project["vcs"], "git");
        assert_eq!(outcome.project["name"], "Cloned");
        assert_eq!(
            outcome.project["canonical"].as_str().unwrap(),
            rally_util::fs::canonicalize(&target).unwrap().display().to_string()
        );

        // Re-adding the clone dedupes by identity/canonical instead of a second row.
        let again = create(&bus, request(&target, Existing)).await.unwrap();
        assert!(again.already_exists);
        assert_eq!(again.project["id"], outcome.project["id"]);
        assert_eq!(rally_core::project::list(&bus, false).unwrap().len(), 1);
    }
    #[test]
    fn delete_ownership_mirrors_the_sidebar() {
        let projects = vec![
            ("global".to_string(), "/home/me".to_string()),
            ("outer".to_string(), "/home/me/app".to_string()),
            ("inner".to_string(), "/home/me/app/nested".to_string()),
        ];
        let row = |id: &str, project: &str, directory: &str, parent: Option<&str>| SessionRow {
            id: id.into(),
            project_id: project.into(),
            directory: directory.into(),
            parent_id: parent.map(str::to_string),
        };
        let sessions = vec![
            // Longest containing folder wins over the recorded id.
            row("ses_inner", "global", "/home/me/app/nested/src", None),
            row("ses_outer", "inner", "/home/me/app", None),
            // No containing folder: the recorded project id decides.
            row("ses_elsewhere", "inner", "/elsewhere/work", None),
            // A sibling folder sharing a name prefix is not contained.
            row("ses_prefix", "outer", "/home/me/app-other", None),
            // Children cascade with their parent, never listed separately.
            row("ses_child", "inner", "/home/me/app/nested", Some("ses_inner")),
            // An orphan child is a root, so it cannot be silently kept.
            row("ses_orphan", "inner", "/home/me/app/nested", Some("ses_gone")),
        ];
        assert_eq!(
            owned_root_sessions(&projects, &sessions, "inner"),
            ["ses_inner", "ses_elsewhere", "ses_orphan"]
        );
        assert_eq!(owned_root_sessions(&projects, &sessions, "outer"), ["ses_outer"]);
        assert!(owned_root_sessions(&projects, &sessions, "missing").is_empty());

        // Deleting "inner" must not cascade-delete threads recorded under
        // it but owned elsewhere: ses_outer lives in outer's folder.
        let roots = owned_root_sessions(&projects, &sessions, "inner");
        assert_eq!(
            surviving_reassignments(&projects, &sessions, "inner", &roots),
            [("ses_outer".to_string(), "outer".to_string())]
        );
    }

    fn project_row(id: &str, canonical: &str, updated: i64, archived: bool) -> ProjectRow {
        ProjectRow { id: id.into(), canonical: canonical.into(), updated, archived }
    }

    #[test]
    fn ownership_set_mirrors_gui_dedupe() {
        // Same folder three ways: the shared global identity, an older real
        // row and a newer real row. The GUI keeps the newest real row; the
        // backend must attribute (and delete) exactly what the GUI counted.
        let rows = vec![
            project_row("global", "/home/me/app", 900, false),
            project_row("stale", "/home/me/app/", 100, false),
            project_row("current", "/home/me/app", 200, false),
            // A server-archived row is not in the GUI list at all: its
            // nested folder must not shadow the visible outer project.
            project_row("archived-inner", "/home/me/app/nested", 500, true),
            project_row("outer", "/home/me", 50, false),
        ];
        let known = ownership_projects(&rows, "current", &[]);
        assert_eq!(
            known,
            [
                ("current".to_string(), "/home/me/app".to_string()),
                ("outer".to_string(), "/home/me".to_string()),
            ]
        );
        // Equal rank and update time: first-seen wins, deterministically,
        // in both orders (the GUI's stable sort), never max_by_key's last.
        let tied = vec![
            project_row("first", "/a", 10, false),
            project_row("second", "/a", 10, false),
        ];
        assert_eq!(ownership_projects(&tied, "first", &[])[0].0, "first");
        let tied_rev: Vec<_> = tied.iter().rev().cloned().collect();
        assert_eq!(ownership_projects(&tied_rev, "second", &[])[0].0, "second");

        // The archived target itself stays in the set (deletable, owns its
        // threads) when no visible row shares its folder…
        let known = ownership_projects(&rows, "archived-inner", &[]);
        assert!(known.iter().any(|(id, _)| id == "archived-inner"), "{known:?}");
        // …but loses its folder to a visible duplicate, matching the GUI
        // attribution the dialog counted under the visible row.
        let rows = vec![
            project_row("archived", "/home/me/app", 900, true),
            project_row("visible", "/home/me/app", 100, false),
        ];
        assert_eq!(
            ownership_projects(&rows, "archived", &[]),
            [("visible".to_string(), "/home/me/app".to_string())]
        );
    }

    #[test]
    fn local_only_nested_project_keeps_its_threads() {
        // A legacy local project nested inside the server target: the GUI
        // counts its threads under the local project, so deleting the
        // target must neither delete them nor cascade-kill them via the
        // recorded project id.
        let rows = vec![project_row("target", "/home/me/app", 100, false)];
        let known = ownership_projects(&rows, "target", &["/home/me/app/local".to_string()]);
        let row = |id: &str, project: &str, directory: &str| SessionRow {
            id: id.into(),
            project_id: project.into(),
            directory: directory.into(),
            parent_id: None,
        };
        let sessions = vec![
            row("ses_target", "target", "/home/me/app/src"),
            row("ses_local", "target", "/home/me/app/local/src"),
        ];
        let roots = owned_root_sessions(&known, &sessions, "target");
        assert_eq!(roots, ["ses_target"]);
        // Recorded under the target but owned by the local folder: it
        // survives, re-recorded under global (no server row exists).
        assert_eq!(
            surviving_reassignments(&known, &sessions, "target", &roots),
            [("ses_local".to_string(), "global".to_string())]
        );
        // A local folder the server already knows loses de-duplication and
        // must not shadow the server row.
        let known = ownership_projects(&rows, "target", &["/home/me/app".to_string()]);
        assert_eq!(known, [("target".to_string(), "/home/me/app".to_string())]);
        // Relative exclude folders are refused, never guessed at.
        assert!(validate_exclude_folders(&["relative/dir".to_string()]).is_err());
        assert_eq!(
            validate_exclude_folders(&["/a".to_string(), "/a/".to_string()]).unwrap(),
            ["/a"]
        );
    }

    /// Insert the minimum rows `finalize_delete` touches.
    fn seed_delete_db(db: &rally_storage::Database) {
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, sandboxes, time_created, time_updated) VALUES
                   ('target', '/home/me/app', '[]', 1, 1),
                   ('winner', '/home/me/app', '[]', 1, 2),
                   ('outer', '/home/me', '[]', 1, 1);
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES
                   ('ses_survivor', 'target', 's', '/home/me', '1', 1, 1);
                 INSERT INTO permission (id, project_id, action, resource, time_created, time_updated) VALUES
                   ('per_1', 'target', 'edit', '/home/me/app/**', 1, 1),
                   ('per_2', 'winner', 'edit', '/home/me/app/**', 1, 1),
                   ('per_3', 'target', 'bash', 'ls *', 1, 1);
                 INSERT INTO project_directory (project_id, directory, time_created) VALUES
                   ('target', '/home/me/app', 1), ('winner', '/home/me/app', 1),
                   ('target', '/home/me/app-clone', 1);
                 INSERT INTO worktree (project_id, directory, time_created) VALUES
                   ('target', '/home/me/app', 1), ('target', '/home/me/app-clone', 1);",
            )
        })
        .unwrap();
    }

    fn count(db: &rally_storage::Database, sql: &str) -> i64 {
        db.with(|c| c.query_row(sql, [], |r| r.get(0))).unwrap()
    }

    #[test]
    fn finalize_delete_aborts_on_a_thread_created_during_deletion() {
        let db = rally_storage::Database::memory().unwrap();
        seed_delete_db(&db);
        // ses_survivor is accounted for; a newcomer recorded under the
        // target after the snapshot is not, and must not cascade-die.
        db.with(|c| {
            c.execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated)                  VALUES ('ses_new', 'target', 's', '/home/me/app', '1', 2, 2)",
                [],
            )
        })
        .unwrap();
        let reassignments = vec![("ses_survivor".to_string(), "outer".to_string())];
        let error = finalize_delete(&db, "target", &reassignments, Some("winner"), 3, 10).unwrap_err();
        match error {
            FinalizeError::Raced(message) => {
                assert!(message.contains("was not deleted"), "{message}");
                assert!(message.contains("3 threads were already deleted"), "{message}");
            }
            other => panic!("expected Raced, got {other:?}"),
        }
        // Rolled back whole: project, newcomer, survivor recording and
        // approvals all untouched, so a retry recounts honestly.
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project WHERE id = 'target'"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM session_v2 WHERE project_id = 'target'"), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM permission WHERE project_id = 'target'"), 2);
    }

    #[test]
    fn finalize_delete_preserves_approvals_under_the_duplicate_winner() {
        let db = rally_storage::Database::memory().unwrap();
        seed_delete_db(&db);
        let reassignments = vec![("ses_survivor".to_string(), "outer".to_string())];
        finalize_delete(&db, "target", &reassignments, Some("winner"), 0, 10).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project WHERE id = 'target'"), 0);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM session_v2 WHERE id = 'ses_survivor' AND project_id = 'outer'"),
            1
        );
        // per_3 moved to the winner; per_1 duplicated the winner's own
        // approval and was dropped instead of violating the unique index.
        assert_eq!(count(&db, "SELECT COUNT(*) FROM permission WHERE project_id = 'winner'"), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM permission WHERE project_id = 'target'"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project_directory WHERE project_id = 'winner'"), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM worktree WHERE project_id = 'winner'"), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM worktree WHERE project_id = 'target'"), 0);
    }

    #[test]
    fn finalize_delete_without_a_winner_removes_approvals_not_widens_them() {
        let db = rally_storage::Database::memory().unwrap();
        seed_delete_db(&db);
        let reassignments = vec![("ses_survivor".to_string(), "global".to_string())];
        finalize_delete(&db, "target", &reassignments, None, 0, 10).unwrap();
        // Approvals die with the project (the dialog discloses this); they
        // are never re-recorded under global, which would widen their scope.
        assert_eq!(count(&db, "SELECT COUNT(*) FROM permission WHERE project_id IN ('target', 'global')"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project WHERE id = 'global' AND time_archived IS NOT NULL"), 1);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM session_v2 WHERE id = 'ses_survivor' AND project_id = 'global'"),
            1
        );
    }
}
