import { describe, expect, it } from "vitest";

import {
  approvalSentence,
  parseApprovalRequests,
} from "./ApproveAgentPage";
import {
  parseVcsContext,
  parseWorkingTree,
  summarizeWorkingTree,
} from "./IssuesPage";
import { orderBranches, parseBranches, parseThreads } from "./PullRequestsPage";

describe("parseWorkingTree (GET /api/vcs/status)", () => {
  it("parses the server's real shape: status words, not letters", () => {
    expect(
      parseWorkingTree([
        { file: "a.txt", additions: 1, deletions: 1, status: "modified" },
        { file: "gone.txt", additions: 0, deletions: 1, status: "deleted" },
        { file: "new.txt", additions: 1, deletions: 0, status: "added" },
      ]),
    ).toEqual([
      { file: "a.txt", status: "modified", additions: 1, deletions: 1 },
      { file: "gone.txt", status: "deleted", additions: 0, deletions: 1 },
      { file: "new.txt", status: "added", additions: 1, deletions: 0 },
    ]);
  });

  it("drops malformed rows and never invents a status", () => {
    expect(
      parseWorkingTree([
        { additions: 3 },
        "nope",
        null,
        { file: "x.ts", status: "renamed", additions: -2, deletions: "4" },
      ]),
    ).toEqual([{ file: "x.ts", status: "unknown", additions: 0, deletions: 0 }]);
    expect(parseWorkingTree({ data: [] })).toEqual([]);
    expect(parseWorkingTree(null)).toEqual([]);
  });

  it("summarizes counts and line totals", () => {
    const summary = summarizeWorkingTree(
      parseWorkingTree([
        { file: "a", status: "added", additions: 5, deletions: 0 },
        { file: "b", status: "modified", additions: 2, deletions: 3 },
        { file: "c", status: "modified", additions: 1, deletions: 1 },
        { file: "d", status: "deleted", additions: 0, deletions: 9 },
      ]),
    );
    expect(summary).toEqual({
      total: 4,
      added: 1,
      modified: 2,
      deleted: 1,
      additions: 8,
      deletions: 13,
    });
  });
});

describe("parseVcsContext (GET /api/vcs)", () => {
  it("reads provider and current/default branch", () => {
    expect(
      parseVcsContext({
        provider: "git",
        branch: { current: "feature", default: "main" },
      }),
    ).toEqual({ provider: "git", currentBranch: "feature", defaultBranch: "main" });
  });

  it("reports no repository instead of guessing one", () => {
    expect(parseVcsContext({ branch: {} })).toEqual({
      provider: null,
      currentBranch: null,
      defaultBranch: null,
    });
    expect(parseVcsContext(null)).toEqual({
      provider: null,
      currentBranch: null,
      defaultBranch: null,
    });
  });
});

describe("parseBranches (GET /api/vcs/branch)", () => {
  it("parses the server's real shape: plain strings, not objects", () => {
    // Regression: the old page read branch.name off these strings and
    // rendered every branch as "undefined".
    expect(parseBranches(["main", "feature"])).toEqual(["main", "feature"]);
  });

  it("tolerates objects and drops junk", () => {
    expect(parseBranches([{ name: "dev" }, 42, "", null])).toEqual(["dev"]);
    expect(parseBranches(undefined)).toEqual([]);
  });

  it("orders the current branch first and dedupes", () => {
    expect(orderBranches(["main", "feature", "main"], "feature")).toEqual([
      "feature",
      "main",
    ]);
    expect(orderBranches(["main"], "gone")).toEqual(["main"]);
    expect(orderBranches(["main"], null)).toEqual(["main"]);
  });
});

describe("parseThreads (GET /api/session)", () => {
  it("accepts a bare array and the { data } envelope, filtering terminals", () => {
    const rows = [
      { id: "ses_a", title: "One" },
      { id: "pty_b", title: "Terminal" },
      { title: "no id" },
    ];
    expect(parseThreads(rows).map((s) => s.id)).toEqual(["ses_a"]);
    expect(parseThreads({ data: rows }).map((s) => s.id)).toEqual(["ses_a"]);
    expect(parseThreads(null)).toEqual([]);
  });
});

describe("parseApprovalRequests (GET /api/permission/request)", () => {
  it("parses queue rows with resources and save patterns", () => {
    expect(
      parseApprovalRequests([
        {
          id: "per_1",
          sessionID: "ses_a",
          action: "shell",
          resources: ["git push"],
          save: ["git push *"],
        },
        { id: "per_2", sessionID: "ses_b", action: "edit", resources: ["/x/y.ts"] },
      ]),
    ).toEqual([
      {
        id: "per_1",
        sessionID: "ses_a",
        action: "shell",
        resources: ["git push"],
        save: ["git push *"],
        message: null,
      },
      {
        id: "per_2",
        sessionID: "ses_b",
        action: "edit",
        resources: ["/x/y.ts"],
        save: [],
        message: null,
      },
    ]);
  });

  it("drops rows that cannot be answered (no id / session)", () => {
    expect(
      parseApprovalRequests([{ action: "shell" }, { id: "x" }, "nope", null]),
    ).toEqual([]);
    expect(parseApprovalRequests({})).toEqual([]);
  });

  it("phrases requests in plain words, masking display text", () => {
    const [shell, edit, bare] = parseApprovalRequests([
      { id: "1", sessionID: "s", action: "shell", resources: ["rm -rf build", "x"] },
      { id: "2", sessionID: "s", action: "edit", resources: ["/home/u/app.ts"] },
      { id: "3", sessionID: "s", action: "webfetch", resources: ["*"] },
    ]);
    expect(approvalSentence(shell!)).toBe("Run a command: rm -rf build and 1 more.");
    expect(approvalSentence(edit!)).toBe("Change a file: app.ts.");
    expect(approvalSentence(bare!)).toBe("Fetch a web page.");
  });
});
