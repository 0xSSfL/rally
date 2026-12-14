//! HO-41: the Work-vault knowledge schema, project mapping and validator.
//!
//! The Work vault is organised by hand — `AGENTS.md`, `REPOS.md`, project indexes,
//! docs/wiki, decisions, work logs, templates, validation scripts. This module adds a
//! structured layer **on top of** that structure and never replaces it (`H-PK6`):
//!
//! - [`note`] — the note properties rally reads (project, type, status, source,
//!   created/updated, tags, observations), each note's derived freshness, and the
//!   summary shape a read-only index would show.
//! - [`vault`] — the D14 path policy: one project maps to exactly one configured
//!   subdirectory, canonical and jailed, with no symlinks, no vault root without
//!   confirmation, and no personal or creative vaults.
//! - [`validate`] — the reader that produces findings with file and line, and never
//!   writes.
//!
//! Read-only retrieval is the only mode (D1, D13): the module has no write path, no
//! import and no export. Retrieval itself is HO-22's surface; this module is the schema
//! it reads. Everything here runs headless and needs no Obsidian client.

pub mod consolidate;
pub mod dashboard;
pub mod frontmatter;
pub mod index;
pub mod note;
pub mod validate;
pub mod vault;

pub use note::{Date, Freshness, Note, NoteSummary, NoteType, Observation, Status};
pub use validate::{Finding, Level, Report, Rules};
pub use vault::{MapProblem, ProjectMap, ProjectScope, ScopeError, VaultPolicy, VaultScope};

/// Resolve HO-41 settings for one location from its configuration entries.
///
/// `None` when the location configures no knowledge scope: that is the opt-in default
/// (D1). A configured but disabled key is also `None`. A configured scope is resolved
/// and jailed here, so callers only ever see a [`VaultScope`] that passed the policy.
pub fn settings(entries: &[rally_config::Entry]) -> Option<KnowledgeSettings> {
    let knowledge = rally_config::fold::knowledge(entries)?;
    if knowledge.enabled == Some(false) {
        return None;
    }
    let vault = knowledge.vault.clone()?;
    Some(KnowledgeSettings {
        vault,
        vault_roots: knowledge.vault_roots.clone().unwrap_or_default(),
        budget_tokens: knowledge.budget_tokens.unwrap_or(2_000),
        stale_after_days: knowledge.stale_after_days.unwrap_or(180) as i64,
    })
}

/// The resolved `knowledge` settings for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeSettings {
    /// The configured project subdirectory (unexpanded, as written).
    pub vault: String,
    /// The configured, human-approved vault roots.
    pub vault_roots: Vec<String>,
    /// The largest retrieval budget a caller may ask for.
    pub budget_tokens: u64,
    /// Age after which a note counts as stale.
    pub stale_after_days: i64,
}

impl KnowledgeSettings {
    /// Resolve the configured scope against `home`, applying the D14 policy. The
    /// default policy refuses vault roots without confirmation and never opens a
    /// personal or creative vault.
    pub fn scope(&self, home: &std::path::Path) -> Result<VaultScope, ScopeError> {
        vault::resolve_scope(&self.vault, &self.vault_roots, home, &VaultPolicy::default())
    }
}

/// Read one scope's notes for a consolidation pass: the validated rows plus the bodies the
/// pass needs. Read-only; a body that cannot be read is skipped, never guessed.
pub fn sources(scope: &VaultScope, rules: &Rules) -> (validate::Report, Vec<consolidate::Source>) {
    let report = validate::validate(scope, rules);
    let mut out = Vec::with_capacity(report.notes.len());
    for row in &report.notes {
        let path = scope.directory.join(&row.path);
        let Ok(body) = std::fs::read_to_string(&path) else { continue };
        out.push(consolidate::Source { path: row.path.clone(), row: row.clone(), body });
    }
    (report, out)
}

/// Run the consolidation pass over a scope and return its review queue. Nothing is written,
/// to the vault or to rally's store: the proposals are values.
pub fn review(scope: &VaultScope, rules: &Rules) -> (validate::Report, consolidate::Review) {
    let (report, sources) = sources(scope, rules);
    let review = consolidate::review(&rules.project, &sources, rules.today);
    (report, review)
}
