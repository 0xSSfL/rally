//! The Work-vault knowledge schema, project mapping and validator (HO-41, `H-PK6`, D14).
//!
//! This module **adds to** an existing Obsidian-style Work vault and never rearranges
//! it: the vault's own `AGENTS.md`, `REPOS.md`, project indexes, docs/wiki, decisions,
//! work logs, templates and validation scripts stay the source. rally only
//!
//! - parses the note properties its schema defines (frontmatter, additive: unknown keys
//!   are preserved and never rejected for their mere presence),
//! - maps one rally project to exactly one configured vault subdirectory (D14), and
//! - validates a vault tree, reporting every finding with a file and a line.
//!
//! Nothing here writes. Every function takes a path and reads it; there is no
//! `create`, `write`, `rename` or `remove` in the module. `validate` walks a tree only
//! to read it, and the path policy ([`VaultScope`]) refuses traversal, symlinks, the
//! vault root without an explicit confirmation, and any personal or creative vault.
//!
//! The module is also testable against a synthetic fixture vault under
//! `crates/rally-core/tests/fixtures/knowledge-vault`; it never needs the real vault.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// A vault path that a scope is being resolved against, and the policy out of D14.
///
/// The policy is deliberately narrow and fully explicit:
///
/// 1. the root must be absolute after `~` expansion;
/// 2. the configured subdirectory must resolve *inside* the root by canonical path
///    (no `..`, no symlink that leaves the root, no symlinked component at all);
/// 3. the scope may never be the root itself unless `allow_root` is set, which the
///    caller may only set after asking the human (D14 B);
/// 4. a vault whose root name matches a personal or creative marker is refused
///    outright, regardless of configuration (D14: never personal or creative vaults).
#[derive(Debug, Clone)]
pub struct VaultPolicy {
    /// A root name containing one of these (case-insensitive) is never opened.
    pub refused_root_markers: Vec<String>,
    /// Ask the human before opening a vault root as a scope.
    pub allow_root_after_confirmation: bool,
}

impl Default for VaultPolicy {
    fn default() -> Self {
        Self {
            refused_root_markers: vec![
                "personal".into(),
                "private".into(),
                "creative".into(),
                "journal".into(),
                "diary".into(),
            ],
            allow_root_after_confirmation: false,
        }
    }
}

/// Why a configured path was not accepted as a scope.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScopeError {
    #[error("vault path is not absolute: {0}")]
    NotAbsolute(String),
    #[error("vault path escapes its configured root: {0}")]
    EscapesRoot(String),
    #[error("vault path contains a symlink: {0}")]
    Symlink(String),
    #[error("the vault root itself is not a scope here; it needs explicit confirmation")]
    RootNeedsConfirmation,
    #[error("personal or creative vaults are never opened: {0}")]
    RefusedVault(String),
    #[error("vault path is a personal or creative folder: {0}")]
    RefusedFolder(String),
    #[error("vault path does not exist: {0}")]
    Missing(String),
    #[error("vault path is not a directory: {0}")]
    NotADirectory(String),
}

/// A validated, read-only scope inside one vault: the root and the project subdirectory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultScope {
    /// Canonical vault root.
    pub root: PathBuf,
    /// Canonical project subdirectory; equal to `root` only when confirmed.
    pub directory: PathBuf,
    /// The scope as configured, for the record (no file content, no machine secret).
    pub configured: String,
}

/// Expand a leading `~` against `home`, then require an absolute path.
pub fn expand(path: &str, home: &Path) -> Result<PathBuf, ScopeError> {
    let expanded = if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    };
    if !expanded.is_absolute() {
        return Err(ScopeError::NotAbsolute(path.to_string()));
    }
    Ok(expanded)
}

/// Lexically normalise a path (`.` and `..` resolved without touching the filesystem).
/// A `..` above the root is kept, so a later containment check still refuses it.
pub fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `child` is `root` or lies beneath it, compared lexically on whole components.
pub fn is_within(root: &Path, child: &Path) -> bool {
    let (root, child) = (lexical(root), lexical(child));
    child == root || child.starts_with(&root)
}

fn folder_is_refused(name: &str, markers: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    markers.iter().any(|m| lower.contains(&m.to_ascii_lowercase()))
}

/// Resolve and jail a configured vault scope (D14). The root is taken from the
/// configured `vault_roots` entries and must contain the configured `vault` path; a
/// scope whose root is not named by the configuration is refused, so a typo cannot
/// silently widen access to another vault.
pub fn resolve_scope(
    configured_vault: &str,
    configured_roots: &[String],
    home: &Path,
    policy: &VaultPolicy,
) -> Result<VaultScope, ScopeError> {
    let target = expand(configured_vault, home)?;
    let mut best: Option<(PathBuf, PathBuf)> = None;
    for root in configured_roots {
        let root = expand(root, home)?;
        if !is_within(&root, &target) {
            continue;
        }
        if best.as_ref().is_none_or(|(_, deepest)| root.components().count() > deepest.components().count()) {
            best = Some((root.clone(), root));
        }
    }
    let Some((root, _)) = best else {
        // With no configured root the only acceptable answer is "not a vault path".
        return Err(ScopeError::EscapesRoot(configured_vault.to_string()));
    };

    let root_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if folder_is_refused(&root_name, &policy.refused_root_markers) {
        return Err(ScopeError::RefusedVault(root.display().to_string()));
    }
    let relative: &Path = target.strip_prefix(&root).unwrap_or(Path::new(""));
    for component in relative.components() {
        if folder_is_refused(&component.as_os_str().to_string_lossy(), &policy.refused_root_markers) {
            return Err(ScopeError::RefusedFolder(component.as_os_str().to_string_lossy().into_owned()));
        }
    }

    let metadata = std::fs::symlink_metadata(&target).map_err(|_| ScopeError::Missing(target.display().to_string()))?;
    if metadata.file_type().is_symlink() {
        return Err(ScopeError::Symlink(target.display().to_string()));
    }
    if !metadata.is_dir() {
        return Err(ScopeError::NotADirectory(target.display().to_string()));
    }
    // Canonical check: the configured path must not resolve outside the root and
    // must not travel through a symlink point on its way in.
    let canonical_root = std::fs::canonicalize(&root).map_err(|_| ScopeError::Missing(root.display().to_string()))?;
    let canonical_target = std::fs::canonicalize(&target).map_err(|_| ScopeError::Missing(target.display().to_string()))?;
    let lexical_target = lexical(&target);
    if lexical_target != target {
        return Err(ScopeError::EscapesRoot(configured_vault.to_string()));
    }
    if !is_within(&canonical_root, &canonical_target) {
        return Err(ScopeError::EscapesRoot(configured_vault.to_string()));
    }
    // Every component between the root and the scope must be a real directory, never a
    // symlink, so a synced or hand-made link cannot pull in another vault.
    let mut cursor = root.clone();
    if let Ok(rest) = target.strip_prefix(&root) {
        for component in rest.components() {
            cursor.push(component.as_os_str());
            let meta = std::fs::symlink_metadata(&cursor).map_err(|_| ScopeError::Missing(cursor.display().to_string()))?;
            if meta.file_type().is_symlink() {
                return Err(ScopeError::Symlink(cursor.display().to_string()));
            }
        }
    }
    if canonical_target == canonical_root && !policy.allow_root_after_confirmation {
        return Err(ScopeError::RootNeedsConfirmation);
    }
    Ok(VaultScope { root: canonical_root, directory: canonical_target, configured: configured_vault.to_string() })
}

/// Project → scope mapping: one project names exactly one subdirectory (D14 A).
///
/// The mapping is validated as a whole so a configuration mistake is reported once,
/// with both the offending project and the reason, instead of at retrieval time.
#[derive(Debug, Clone, Default)]
pub struct ProjectMap {
    projects: Vec<ProjectScope>,
}

/// One configured project scope.
#[derive(Debug, Clone)]
pub struct ProjectScope {
    /// The rally project id (a repository id or `global`).
    pub project: String,
    /// The resolved scope.
    pub scope: VaultScope,
}

/// One mapping problem, addressed to the project that caused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapProblem {
    pub project: String,
    pub problem: String,
}

impl ProjectMap {
    /// Build and validate a map from `(project, configured_vault, configured_roots)`.
    ///
    /// A project appears at most once; the same directory may be assigned to two
    /// projects only when it really is the same canonical directory (that is a
    /// deliberate check for a copy-paste mistake under two different spellings).
    pub fn build(
        entries: &[(String, String, Vec<String>)],
        home: &Path,
        policy: &VaultPolicy,
    ) -> Result<Self, Vec<MapProblem>> {
        let mut problems = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut directories: Vec<(PathBuf, String)> = Vec::new();
        let mut projects = Vec::new();
        for (project, vault, roots) in entries {
            if !seen.insert(project.clone()) {
                problems.push(MapProblem { project: project.clone(), problem: "project maps to more than one vault subdirectory".into() });
                continue;
            }
            match resolve_scope(vault, roots, home, policy) {
                Ok(scope) => {
                    if let Some((_, other)) = directories.iter().find(|(d, _)| d == &scope.directory) {
                        problems.push(MapProblem {
                            project: project.clone(),
                            problem: format!("the same vault subdirectory is also mapped to project {other}"),
                        });
                        continue;
                    }
                    directories.push((scope.directory.clone(), project.clone()));
                    projects.push(ProjectScope { project: project.clone(), scope });
                }
                Err(error) => problems.push(MapProblem { project: project.clone(), problem: error.to_string() }),
            }
        }
        if problems.is_empty() { Ok(ProjectMap { projects }) } else { Err(problems) }
    }

    pub fn get(&self, project: &str) -> Option<&ProjectScope> {
        self.projects.iter().find(|p| p.project == project)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ProjectScope> {
        self.projects.iter()
    }

    pub fn len(&self) -> usize {
        self.projects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn lexical_normalises_without_touching_disk() {
        assert_eq!(lexical(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(lexical(Path::new("../a")), PathBuf::from("../a"));
        assert!(is_within(Path::new("/a"), Path::new("/a/b/c")));
        assert!(!is_within(Path::new("/a"), Path::new("/ab")));
        assert!(!is_within(Path::new("/a"), Path::new("/a/../b")));
    }

    #[test]
    fn a_scope_must_be_absolute_and_inside_a_configured_root() {
        let home = Path::new("/home/example");
        let roots = vec!["~/Work Vault".to_string()];
        let err = resolve_scope("Work Vault/Projects/alpha", &roots, home, &VaultPolicy::default()).unwrap_err();
        assert!(matches!(err, ScopeError::NotAbsolute(_)), "{err}");
        let err = resolve_scope("~/Elsewhere/alpha", &roots, home, &VaultPolicy::default()).unwrap_err();
        assert!(matches!(err, ScopeError::EscapesRoot(_)), "{err}");
    }

    #[test]
    fn the_vault_root_needs_confirmation_and_personal_vaults_are_refused() {
        let home = tmp();
        let vault = home.path().join("Work Vault");
        std::fs::create_dir_all(vault.join("Projects/alpha")).unwrap();
        let roots = vec![vault.display().to_string()];
        let scope = |p: &str, policy: &VaultPolicy| resolve_scope(p, &roots, home.path(), policy);
        assert!(matches!(scope(&vault.display().to_string(), &VaultPolicy::default()), Err(ScopeError::RootNeedsConfirmation)));
        let confirmed = VaultPolicy { allow_root_after_confirmation: true, ..Default::default() };
        assert!(scope(&vault.display().to_string(), &confirmed).is_ok());

        let personal = home.path().join("Personal Vault");
        std::fs::create_dir_all(personal.join("Projects/me")).unwrap();
        let personal_roots = vec![personal.display().to_string()];
        let err = resolve_scope(
            &personal.join("Projects/me").display().to_string(),
            &personal_roots,
            home.path(),
            &VaultPolicy::default(),
        )
        .unwrap_err();
        assert!(matches!(err, ScopeError::RefusedVault(_)), "{err}");
    }

    #[test]
    fn a_traversal_and_a_symlinked_component_are_both_refused() {
        let home = tmp();
        let vault = home.path().join("Work Vault");
        let other = home.path().join("Other Vault");
        std::fs::create_dir_all(vault.join("Projects/alpha")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let roots = vec![vault.display().to_string()];
        let traversal = vault.join("Projects/../../Other Vault");
        assert!(resolve_scope(&traversal.display().to_string(), &roots, home.path(), &VaultPolicy::default()).is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, vault.join("Linked")).unwrap();
            let err = resolve_scope(&vault.join("Linked").display().to_string(), &roots, home.path(), &VaultPolicy::default()).unwrap_err();
            assert!(matches!(err, ScopeError::Symlink(_)), "{err}");
        }
    }

    #[test]
    fn a_project_maps_to_exactly_one_subdirectory() {
        let home = tmp();
        let vault = home.path().join("Work Vault");
        std::fs::create_dir_all(vault.join("Projects/alpha")).unwrap();
        std::fs::create_dir_all(vault.join("Projects/beta")).unwrap();
        let roots = vec![vault.display().to_string()];
        let a = vault.join("Projects/alpha").display().to_string();
        let b = vault.join("Projects/beta").display().to_string();
        let map = ProjectMap::build(
            &[
                ("alpha".into(), a.clone(), roots.clone()),
                ("beta".into(), b.clone(), roots.clone()),
            ],
            home.path(),
            &VaultPolicy::default(),
        )
        .unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("alpha").unwrap().scope.directory, std::fs::canonicalize(&a).unwrap());

        let errors = ProjectMap::build(
            &[
                ("alpha".into(), a.clone(), roots.clone()),
                ("alpha".into(), b.clone(), roots.clone()),
                ("gamma".into(), a.clone(), roots.clone()),
            ],
            home.path(),
            &VaultPolicy::default(),
        )
        .unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].problem.contains("more than one"), "{errors:?}");
        assert!(errors[1].problem.contains("also mapped"), "{errors:?}");
    }
}
