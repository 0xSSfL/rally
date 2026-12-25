//! `POST /api/rally/project`: open, create or clone a project folder on this machine.
//!
//! The spec surface has no project-create route — projects appear implicitly when a session resolves
//! its location (`rally_core::project::resolve_and_persist`) — so the GUI could not add a folder, create
//! one, clone into one, persist a name, or learn that a path was relative/missing/a file. This is that
//! missing operation, rally-owned like the import/usage extras.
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
}
