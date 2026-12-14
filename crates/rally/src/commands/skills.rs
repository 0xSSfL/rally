//! `skills pending/approve/reject`: the human decision on staged skill proposals.
//!
//! A skill write proposed by the agent is staged under rally's data dir and never applied by the
//! agent itself. Approval installs it into `<global config>/skills`, which skill discovery already
//! reads as `<dir>/skills`; rejection discards it. Nothing here rewrites or auto-deletes a skill.

use std::path::PathBuf;

use rally_tools::tools::skill::{self, PendingSkill, ScanSeverity};
use rally_util::Global;

use crate::cli::parse::Input;
use crate::term::{EOL, write_stdout};

/// Where approved skills are installed: the global config's `skills` root, an existing discovery
/// root. Keeping them there means no new discovery architecture.
pub fn applied_root(global: &Global) -> PathBuf {
    global.config.join("skills")
}

fn describe(proposal: &PendingSkill) -> String {
    let action = if proposal.delete { "delete" } else { "write" };
    format!(
        "{}  [{action}]  {} file(s)  scan={}  staged {}  session {}",
        proposal.id,
        proposal.files.len(),
        proposal.scan.severity.as_str(),
        proposal.staged_at,
        proposal.session_id
    )
}

pub fn pending(global: &Global) -> anyhow::Result<i32> {
    let list = skill::list_pending(&global.data);
    if list.is_empty() {
        write_stdout(&format!("No pending skill proposals{EOL}"));
        return Ok(0);
    }
    for proposal in list {
        write_stdout(&format!("{}{EOL}", describe(&proposal)));
        if proposal.scan.severity != ScanSeverity::Clean {
            write_stdout(&format!("    findings: {}{EOL}", proposal.scan.reasons()));
        }
    }
    write_stdout(&format!("Approve with `rally skills approve <id>`, reject with `rally skills reject <id>`.{EOL}"));
    Ok(0)
}

/// The shared body of approve/reject, testable without a parsed CLI input.
pub fn decide(global: &Global, id: &str, approve: bool) -> anyhow::Result<i32> {
    if id.is_empty() {
        anyhow::bail!("a skill id is required");
    }
    if approve {
        match skill::approve_pending(&global.data, &applied_root(global), id) {
            Ok(applied) => {
                let what = if applied.deleted { "Approved deletion of" } else { "Approved" };
                write_stdout(&format!("{what} {}{EOL}", applied.id));
                Ok(0)
            }
            Err(error) => Ok(super::report(error)),
        }
    } else {
        match skill::reject_pending(&global.data, id) {
            Ok(()) => {
                write_stdout(&format!("Rejected {id}{EOL}"));
                Ok(0)
            }
            Err(error) => Ok(super::report(error)),
        }
    }
}

pub fn approve(global: &Global, input: &Input) -> anyhow::Result<i32> {
    decide(global, &input.str("id").unwrap_or_default(), true)
}

pub fn reject(global: &Global, input: &Input) -> anyhow::Result<i32> {
    decide(global, &input.str("id").unwrap_or_default(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_tools::tools::skill::SkillWrite;

    fn global(root: &std::path::Path) -> Global {
        Global {
            home: root.join("home"),
            data: root.join("data"),
            cache: root.join("cache"),
            config: root.join("config"),
            state: root.join("state"),
            tmp: root.join("tmp"),
            bin: root.join("bin"),
            log: root.join("log"),
            repos: root.join("repos"),
        }
    }

    fn stage(global: &Global, id: &str) {
        skill::stage_skill(
            &global.data,
            &applied_root(global),
            "ses_test",
            &SkillWrite::Create { id: id.into(), content: format!("# {id}\nDo the thing.") },
        )
        .unwrap();
    }

    #[test]
    fn pending_is_listed_and_approved_into_a_discovery_root() {
        let dir = tempfile::tempdir().unwrap();
        let global = global(dir.path());
        stage(&global, "deploy");
        assert_eq!(skill::list_pending(&global.data).len(), 1);
        assert_eq!(pending(&global).unwrap(), 0);
        assert_eq!(decide(&global, "deploy", true).unwrap(), 0);
        assert!(applied_root(&global).join("deploy/SKILL.md").is_file());
        assert!(skill::list_pending(&global.data).is_empty());
        // The applied root is already read as `<dir>/skills`, so approval needs no new discovery.
        let sources = rally_config::sources::skill_sources(
            &[rally_config::schema::Entry::Directory { path: global.config.clone() }],
            &global.home,
            &global.config,
        );
        assert!(
            sources
                .iter()
                .any(|s| matches!(s, rally_config::sources::SkillSource::Directory { path } if path == &applied_root(&global)))
        );
    }

    #[test]
    fn reject_discards_the_proposal_and_a_missing_one_reports() {
        let dir = tempfile::tempdir().unwrap();
        let global = global(dir.path());
        stage(&global, "deploy");
        assert_eq!(decide(&global, "deploy", false).unwrap(), 0);
        assert!(skill::list_pending(&global.data).is_empty());
        assert_eq!(decide(&global, "deploy", true).unwrap(), 1, "nothing to approve is an error");
    }

    #[test]
    fn an_empty_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let global = global(dir.path());
        assert!(decide(&global, "", true).is_err());
    }
}
