//! Knowledge consolidation as **reviewed proposals** (HO-42, `H-PK6`).
//!
//! Consolidation never rewrites a note. It reads one scope's validated notes and emits
//! [`Proposal`]s: each names the notes it concerns, says why, and carries a textual
//! **diff** a human reads before anything happens. Nothing here writes the vault, and no
//! API applies a proposal; applying is an editor's job, in the editor. That is the
//! acceptance criterion "every proposed change is a diff with a reason; nothing is
//! applied without approval", and it is what makes "a rejected proposal changes nothing"
//! true by construction: a proposal is a value, not an action.
//!
//! The kinds are the four the workstream names:
//!
//! - **retire** a note that is `superseded`/`archived`, or stale with nothing linking to it;
//! - **merge** two notes that share a title slug and a `source` (a real duplicate);
//! - **split** a note that holds more than one `##` heading of the same kind
//!   (a decision log that grew into several decisions);
//! - **relink** a stale note that another note links to with a different path (the link
//!   would break if the target moved), and flag a link to a missing note.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::knowledge::validate::NoteRow;
use crate::knowledge::{Date, Freshness, NoteType, Status};

/// How a proposal changes the vault, if a human accepts it. Never applied by rally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Retire,
    Merge,
    Split,
    Relink,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Retire => "retire",
            Kind::Merge => "merge",
            Kind::Split => "split",
            Kind::Relink => "relink",
        }
    }
}

/// One hunk of a proposal's diff: remove a note, add a note, or rewrite a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Remove a note (retire) or a link (relink) at `path`.
    Remove { path: String, reason: String },
    /// Add a note at `path` with `body` (a merged or split note).
    Add { path: String, body: String, reason: String },
    /// Replace `before` with `after` in `path`, at `line` when known.
    Rewrite { path: String, line: Option<u32>, before: String, after: String },
}

impl Change {
    /// The classic three-line diff form, one line per change.
    pub fn render(&self) -> String {
        match self {
            Change::Remove { path, reason } => format!("--- a/{path}\n+++ /dev/null\n-  ({reason})\n"),
            Change::Add { path, body, reason } => {
                let mut out = format!("--- /dev/null\n+++ b/{path}\n");
                out.push_str(&format!("+  ({reason})\n"));
                for line in body.lines() {
                    out.push('+');
                    out.push_str(line);
                    out.push('\n');
                }
                out
            }
            Change::Rewrite { path, line, before, after } => {
                let header = match line {
                    Some(n) => format!("@@ {path}:{n} @@"),
                    None => format!("@@ {path} @@"),
                };
                format!("{header}\n-{before}\n+{after}\n")
            }
        }
    }
}

/// One reviewable proposal. It is a value: nothing in this module can act on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// Stable id for this proposal in this pass: kind + the paths it concerns.
    pub id: String,
    pub kind: Kind,
    /// Why the proposal exists, in plain words.
    pub reason: String,
    /// The notes it concerns, in path order.
    pub notes: Vec<String>,
    /// The exact changes, each a diff.
    pub changes: Vec<Change>,
    /// `true` while it is only a proposal: always for anything this module returns.
    pub requires_approval: bool,
}

impl Proposal {
    /// The full diff a human reviews: the id, the kind, the reason and every hunk.
    pub fn diff(&self) -> String {
        let mut out = format!("proposal {} ({})\nreason: {}\n", self.id, self.kind.as_str(), self.reason);
        for change in &self.changes {
            out.push_str(&change.render());
        }
        out
    }
}

/// The review queue: every proposal from one pass, plus what was looked at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub project: String,
    pub proposals: Vec<Proposal>,
    /// Notes read during the pass.
    pub considered: usize,
    /// Reference date used for freshness.
    pub today: String,
}

impl Review {
    pub fn count(&self, kind: Kind) -> usize {
        self.proposals.iter().filter(|p| p.kind == kind).count()
    }

    /// A human-readable summary: one block per proposal, then counts.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for proposal in &self.proposals {
            out.push_str(&proposal.diff());
            out.push('\n');
        }
        out.push_str(&format!(
            "{} note(s) considered, {} proposal(s): {} retire, {} merge, {} split, {} relink. Nothing was applied.\n",
            self.considered,
            self.proposals.len(),
            self.count(Kind::Retire),
            self.count(Kind::Merge),
            self.count(Kind::Split),
            self.count(Kind::Relink),
        ));
        out
    }
}

/// One link found in a note body: `[text](target)` or a wiki link `[[target]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub from: String,
    pub line: u32,
    pub target: String,
    pub raw: String,
}

fn links(path: &str, body: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut cursor = line;
        while let Some(start) = cursor.find("[[") {
            let rest = &cursor[start + 2..];
            let Some(end) = rest.find("]]") else { break };
            let target = rest[..end].split('|').next().unwrap_or("").trim();
            if !target.is_empty() {
                out.push(Link { from: path.to_string(), line: index as u32 + 1, target: target.to_string(), raw: cursor[start..start + 2 + end + 2].to_string() });
            }
            cursor = &rest[end + 2..];
        }
        let mut cursor = line;
        while let Some(start) = cursor.find("](") {
            let rest = &cursor[start + 2..];
            let Some(end) = rest.find(')') else { break };
            let target = rest[..end].trim();
            if !target.is_empty() && !target.starts_with("http") && !target.starts_with('#') && !target.starts_with("mailto:") {
                let raw_start = line[..start].rfind('[').unwrap_or(start);
                out.push(Link { from: path.to_string(), line: index as u32 + 1, target: target.to_string(), raw: line[raw_start..start + 2 + end + 1].to_string() });
            }
            cursor = &rest[end + 1..];
        }
    }
    out
}

fn stem(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md")
}

/// A title slug: the note's first `#` heading, lower-cased, non-alphanumerics collapsed.
fn title_slug(body: &str) -> Option<String> {
    let mut in_frontmatter = false;
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if index == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some(title) = trimmed.strip_prefix("# ") {
            let slug: String = title
                .to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { ' ' })
                .collect();
            let slug = slug.split_whitespace().collect::<Vec<_>>().join("-");
            if !slug.is_empty() {
                return Some(slug);
            }
        }
    }
    None
}

/// Count `##` headings (a note with several is a candidate to split).
fn top_sections(body: &str) -> usize {
    let mut in_frontmatter = false;
    let mut in_fence = false;
    let mut count = 0;
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if index == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && trimmed.starts_with("## ") {
            count += 1;
        }
    }
    count
}

/// Markdown for a merged note, produced only as proposal text (never written).
fn merged_body(paths: &[String], bodies: &BTreeMap<String, String>) -> String {
    let mut out = String::from("---\n# consolidation proposal: merged note\nmerge_of: [");
    out.push_str(&paths.join(", "));
    out.push_str("]\n---\n\n");
    for path in paths {
        out.push_str(&format!("<!-- from {path} -->\n\n"));
        if let Some(body) = bodies.get(path) {
            out.push_str(body.trim_end());
            out.push_str("\n\n");
        }
    }
    out
}

/// One note the pass reads: its path, its validated row and its body.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: String,
    pub row: NoteRow,
    pub body: String,
}

/// Produce the review queue for one scope. Pure: reads [`Source`]s, writes nothing.
pub fn review(project: &str, sources: &[Source], today: Date) -> Review {
    let mut proposals = Vec::new();
    let considered = sources.len();
    let present: BTreeSet<&str> = sources.iter().map(|s| s.path.as_str()).collect();
    let bodies: BTreeMap<String, String> = sources.iter().map(|s| (s.path.clone(), s.body.clone())).collect();

    // retire: superseded/archived, or stale with no inbound link
    let mut inbound: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut all_links = Vec::new();
    for source in sources {
        for link in links(&source.path, &source.body) {
            let resolved = resolve_link(&source.path, &link.target);
            inbound.entry(resolved.clone()).or_default().push(source.path.clone());
            all_links.push((source.path.as_str(), link, resolved));
        }
    }
    // Group notes first: the merge and split passes decide what counts as a duplicate or a
    // restructure, and retirement must not contradict them.
    //
    // merge: knowledge notes that share a title slug and a kind.
    let mut by_key: BTreeMap<(String, String), Vec<&Source>> = BTreeMap::new();
    for source in sources {
        let Some(slug) = title_slug(&source.body) else { continue };
        // Only knowledge notes merge: an index or a work log is the vault's own document.
        let kind = match source.row.note_type {
            Some(NoteType::Decision) => "decision",
            Some(NoteType::Wiki) => "wiki",
            Some(NoteType::Runbook) => "runbook",
            _ => continue,
        };
        by_key.entry((slug, kind.to_string())).or_default().push(source);
    }
    let duplicated: BTreeSet<String> =
        by_key.values().filter(|group| group.len() > 1).flat_map(|group| group.iter().map(|s| s.path.clone())).collect();
    let restructured: BTreeSet<String> =
        sources.iter().filter(|s| top_sections(&s.body) >= 3).map(|s| s.path.clone()).collect();

    // retire: superseded/archived, or stale with no inbound link. A note the review is going
    // to merge or split is kept: "delete it" and "keep it, restructured" cannot both be right.
    for source in sources {
        let superseded = matches!(source.row.status, Some(Status::Superseded) | Some(Status::Archived));
        let stale = matches!(source.row.freshness, Freshness::Stale { .. });
        let busy = duplicated.contains(&source.path) || restructured.contains(&source.path);
        if superseded {
            proposals.push(Proposal {
                id: format!("retire:{}", source.path),
                kind: Kind::Retire,
                reason: format!("the note is marked {} and a newer one supersedes it", source.row.status.unwrap().as_str()),
                notes: vec![source.path.clone()],
                changes: vec![Change::Remove { path: source.path.clone(), reason: "status is superseded/archived".into() }],
                requires_approval: true,
            });
        } else if stale && !busy && inbound.get(&source.path).is_none_or(|links| links.is_empty()) {
            proposals.push(Proposal {
                id: format!("retire:{}", source.path),
                reason: "the note is stale and no other note links to it".into(),
                kind: Kind::Retire,
                notes: vec![source.path.clone()],
                changes: vec![Change::Remove { path: source.path.clone(), reason: "stale, unreferenced".into() }],
                requires_approval: true,
            });
        }
    }

    for ((slug, kind), group) in by_key {
        if group.len() < 2 {
            continue;
        }
        let mut paths: Vec<String> = group.iter().map(|s| s.path.clone()).collect();
        paths.sort();
        let target = group.iter().max_by_key(|s| s.row.path.len()).map(|s| s.path.clone()).unwrap_or_default();
        let mut changes = vec![Change::Add { path: target.clone(), body: merged_body(&paths, &bodies), reason: format!("merge {} {kind} notes titled {slug:?}", paths.len()) }];
        for path in &paths {
            if path != &target {
                changes.push(Change::Remove { path: path.clone(), reason: "its content moves into the merged note".into() });
            }
        }
        proposals.push(Proposal {
            id: format!("merge:{slug}:{}", paths.join("+")),
            kind: Kind::Merge,
            reason: format!("{} {kind} notes share the title {slug:?}", paths.len()),
            notes: paths,
            changes,
            requires_approval: true,
        });
    }

    // split: a note with three or more `##` sections reads as several notes.
    for source in sources {
        let sections = top_sections(&source.body);
        if sections >= 3 {
            let mut changes = Vec::new();
            for (i, title) in section_titles(&source.body).into_iter().enumerate() {
                let path = format!("{}-part-{}.md", source.path.trim_end_matches(".md"), i + 1);
                changes.push(Change::Add {
                    path,
                    body: format!("---\nsplit_from: {}\n---\n\n# {}\n", source.path, title),
                    reason: "one section becomes its own note".into(),
                });
            }
            proposals.push(Proposal {
                id: format!("split:{}", source.path),
                kind: Kind::Split,
                reason: format!("the note has {sections} top-level sections and reads as several notes"),
                notes: vec![source.path.clone()],
                changes,
                requires_approval: true,
            });
        }
    }

    // relink: a link to a missing note, or a link to a note whose path moved
    for (from, link, resolved) in &all_links {
        if present.contains(resolved.as_str()) {
            continue;
        }
        // A wiki link to a stem that exists elsewhere is a moved target.
        let moved = sources.iter().find(|s| stem(&s.path) == stem(&link.target)).map(|s| s.path.clone());
        let (reason, after) = match moved {
            Some(new) => (format!("links to {} which moved to {new}", link.target), link.raw.replace(&link.target, &new)),
            None => (format!("links to {} which does not exist", link.target), link.raw.clone()),
        };
        proposals.push(Proposal {
            id: format!("relink:{}:{}", from, link.line),
            kind: Kind::Relink,
            reason,
            notes: vec![from.to_string(), resolved.clone()],
            changes: vec![Change::Rewrite {
                path: from.to_string(),
                line: Some(link.line),
                before: link.raw.clone(),
                after,
            }],
            requires_approval: true,
        });
    }

    // A stable order so two runs on the same vault produce the same queue.
    proposals.sort_by(|a, b| (a.kind.as_str(), &a.id).cmp(&(b.kind.as_str(), &b.id)));
    proposals.dedup_by(|a, b| a.id == b.id);
    Review {
        project: project.to_string(),
        considered,
        today: format!("{:04}-{:02}-{:02}", today.year, today.month, today.day),
        proposals,
    }
}

/// The scope-relative path a link in `from` points at (no `..` escape, `.md` normalised).
pub fn resolve_link(from: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or(target).trim();
    if target.starts_with('/') {
        return target.trim_start_matches('/').to_string();
    }
    let mut parts: Vec<&str> = from.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default();
    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut path = parts.join("/");
    if !path.ends_with(".md") {
        path.push_str(".md");
    }
    path
}

fn section_titles(body: &str) -> Vec<String> {
    let mut in_frontmatter = false;
    let mut out = Vec::new();
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if index == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some(title) = trimmed.strip_prefix("## ") {
            out.push(title.trim().to_string());
        }
    }
    out
}

/// Count the proposals per kind, for the dashboard line.
pub fn counts(review: &Review) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for kind in [Kind::Retire, Kind::Merge, Kind::Split, Kind::Relink] {
        out.insert(kind.as_str(), review.count(kind));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_outside_fences_only() {
        let body = "---\ntitle: x\n---\n\nSee [the runbook](../procedures/deploy.md).\n\n```\n[fake](nope.md)\n```\n\nAnd [[home]] too. http://example.invalid is ignored in links? not as a raw URL.\n";
        let found = links("docs/a.md", body);
        let targets: Vec<_> = found.iter().map(|l| l.target.as_str()).collect();
        assert!(targets.contains(&"../procedures/deploy.md"), "{targets:?}");
        assert!(targets.contains(&"home"), "{targets:?}");
        assert!(!targets.contains(&"nope.md"), "fenced links are code: {targets:?}");
    }

    #[test]
    fn resolving_a_link_climbs_and_appends_markdown() {
        assert_eq!(resolve_link("docs/a.md", "../procedures/deploy.md"), "procedures/deploy.md");
        assert_eq!(resolve_link("docs/a.md", "b.md"), "docs/b.md");
        assert_eq!(resolve_link("docs/a.md", "home"), "docs/home.md");
        assert_eq!(resolve_link("docs/a.md", "../../escape.md"), "escape.md");
    }

    #[test]
    fn a_title_slug_skips_frontmatter_and_a_section_count_skips_code() {
        let body = "---\ntype: decision\n---\n\n# Use Fixture Notes!\n\n## One\n\n## Two\n\n```\n## Not A Section\n```\n";
        assert_eq!(title_slug(body).as_deref(), Some("use-fixture-notes"));
        assert_eq!(top_sections(body), 2);
    }
}
