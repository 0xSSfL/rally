//! Creating a worktree for a branch that does not exist yet.
//!
//! `git worktree add --detach -- <dir> <ref>` requires `<ref>` to resolve, so a task's brand-new
//! `feat/<lead>-<task>` failed on its first child (`fatal: invalid reference: ...`). The create now
//! makes that branch at `HEAD`; an existing reference keeps the detached command, and a name git
//! refuses still fails.

mod common;

use common::*;
use rally_git::{Git, WorktreeKind};

#[tokio::test]
async fn a_new_branch_name_is_created_and_reused_detached() {
    let root = tmp();
    let base = real(root.path());
    let project = base.join("project");
    init_repo(&project);
    let head = git(&project, &["rev-parse", "HEAD"]);
    let branch = "feat/lead-rate-limiting";
    let git_ops = Git::new();
    let repo = git_ops.discover(&project).await.unwrap();
    assert_eq!(git_status(&project, &["rev-parse", "--verify", "--quiet", branch]), 1, "precondition: the branch is absent");

    // First child: the branch does not exist, so it is created on the worktree at HEAD.
    let first = base.join("wt-first");
    git_ops.worktree_create(&repo, &first, Some(branch)).await.unwrap();
    let created = git_ops.discover(&first).await.unwrap();
    assert_eq!(
        git(&first, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        branch,
        "the worktree is on the new task branch"
    );
    assert_eq!(created.worktree, first, "the created worktree is discovered");
    assert_eq!(git(&first, &["rev-parse", "HEAD"]), head, "the branch starts at the source HEAD");
    assert_eq!(git(&project, &["rev-parse", "--verify", "--quiet", branch]), head, "the ref now exists");
    let entries = git_ops.worktree_list(&repo).await.unwrap();
    assert!(entries.iter().any(|e| e.directory == first && e.kind == WorktreeKind::Linked));

    // A second create for the same name reuses the branch, detached, exactly as before.
    let second = base.join("wt-second");
    git_ops.worktree_create(&repo, &second, Some(branch)).await.unwrap();
    assert_eq!(git_status(&second, &["symbolic-ref", "--quiet", "HEAD"]), 1, "the second worktree is detached");
    assert_eq!(git(&second, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&project, &["rev-parse", "--verify", "--quiet", branch]), head, "the branch was not moved");
}

#[tokio::test]
async fn an_existing_reference_and_head_keep_the_detached_create() {
    let root = tmp();
    let base = real(root.path());
    let project = base.join("project");
    init_repo(&project);
    let git_ops = Git::new();
    let repo = git_ops.discover(&project).await.unwrap();

    // `None` is today's plain detached create at HEAD.
    let plain = base.join("wt-plain");
    git_ops.worktree_create(&repo, &plain, None).await.unwrap();
    assert_eq!(git_status(&plain, &["symbolic-ref", "--quiet", "HEAD"]), 1);

    // An existing branch is detached at its commit, and no branch is created or moved.
    git(&project, &["branch", "existing", "HEAD"]);
    let before = git(&project, &["for-each-ref", "--format=%(refname)"]);
    let at_existing = base.join("wt-existing");
    git_ops.worktree_create(&repo, &at_existing, Some("existing")).await.unwrap();
    assert_eq!(git_status(&at_existing, &["symbolic-ref", "--quiet", "HEAD"]), 1, "detached, not checked out");
    assert_eq!(git(&project, &["for-each-ref", "--format=%(refname)"]), before, "no ref changed");
}

#[tokio::test]
async fn an_invalid_branch_name_still_fails_readably() {
    let root = tmp();
    let base = real(root.path());
    let project = base.join("project");
    init_repo(&project);
    let git_ops = Git::new();
    let repo = git_ops.discover(&project).await.unwrap();

    for name in ["bad//name", "../../evil", "nope~1"] {
        let directory = base.join(format!("wt-{}", name.replace(['/', '~'], "-")));
        let error = git_ops.worktree_create(&repo, &directory, Some(name)).await.expect_err(name);
        assert_eq!(error.operation, rally_git::WorktreeOperation::Create);
        assert!(error.message.contains("not a valid branch name"), "{name}: {}", error.message);
        assert!(!directory.exists(), "{name}: nothing was created");
    }
}
