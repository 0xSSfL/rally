import { describe, expect, it } from "vitest";

import {
  branchChipLabel,
  checkTone,
  parseGitHubStatus,
  prConfirmText,
  pushConfirmText,
  summarizeChecks,
  type GitHubStatus,
} from "./github";

const STATUS: GitHubStatus = {
  directory: "/home/user/Work/rally",
  branch: "fix/gui-audit-findings",
  dirtyFiles: 3,
  upstream: "origin/fix/gui-audit-findings",
  ahead: 2,
  behind: 0,
  ghAvailable: true,
  repo: { nameWithOwner: "0xSSfL/rally", url: "https://github.com/0xSSfL/rally", defaultBranch: "main" },
  pr: null,
};

describe("parseGitHubStatus", () => {
  it("degrades malformed payloads to null", () => {
    expect(parseGitHubStatus(null)).toBeNull();
    expect(parseGitHubStatus({})).toBeNull();
    expect(parseGitHubStatus({ directory: 4 })).toBeNull();
  });

  it("parses branch, repo, PR, checks and comments", () => {
    const parsed = parseGitHubStatus({
      ...STATUS,
      pr: {
        number: 91,
        title: "GUI audit fixes",
        url: "https://github.com/0xSSfL/rally/pull/91",
        state: "OPEN",
        isDraft: false,
        mergeable: "MERGEABLE",
        reviewDecision: null,
        baseRefName: "main",
        headRefName: "fix/gui-audit-findings",
        checks: [
          { name: "ci", status: "COMPLETED", conclusion: "SUCCESS", url: "https://x/1" },
          { name: "bad" },
          { status: "COMPLETED" },
        ],
        comments: [{ author: "user", body: "looks good", createdAt: "2026-12-23T10:00:00Z", url: null }],
      },
    });
    expect(parsed?.branch).toBe("fix/gui-audit-findings");
    expect(parsed?.pr?.number).toBe(91);
    expect(parsed?.pr?.checks).toHaveLength(2);
    expect(parsed?.pr?.comments[0]?.author).toBe("user");
  });
});

describe("checks", () => {
  it("tones and summary count pass/fail/pending honestly", () => {
    const checks = [
      { name: "a", status: "COMPLETED", conclusion: "SUCCESS", url: null },
      { name: "b", status: "COMPLETED", conclusion: "FAILURE", url: null },
      { name: "c", status: "IN_PROGRESS", conclusion: null, url: null },
      { name: "d", status: "COMPLETED", conclusion: "SKIPPED", url: null },
    ];
    expect(checks.map(checkTone)).toEqual(["pass", "fail", "pending", "neutral"]);
    const summary = summarizeChecks(checks);
    expect(summary).toMatchObject({ total: 4, passed: 1, failed: 1, pending: 1 });
    expect(summary.label).toContain("1 failing");
    expect(summarizeChecks([]).label).toBe("No checks reported");
  });
});

describe("branch chip + confirm wording", () => {
  it("chip shows dirty and ahead, and says not pushed yet without upstream", () => {
    expect(branchChipLabel(STATUS)).toBe("fix/gui-audit-findings · 3 uncommitted · 2 ahead");
    expect(branchChipLabel({ ...STATUS, upstream: null, ahead: null, dirtyFiles: 0 })).toContain(
      "not pushed yet",
    );
    expect(branchChipLabel({ ...STATUS, branch: null })).toBe("Detached HEAD");
  });

  it("push confirm names branch, repo and the dirty caveat", () => {
    const text = pushConfirmText(STATUS);
    expect(text).toContain("fix/gui-audit-findings");
    expect(text).toContain("0xSSfL/rally");
    expect(text).toContain("stay local");
  });

  it("PR confirm names base branch and publishing consequence", () => {
    expect(prConfirmText(STATUS, "My PR")).toContain("into main");
    expect(prConfirmText(STATUS, "My PR")).toContain("publishes");
    expect(prConfirmText(STATUS, "")).toContain("--fill");
  });
});
