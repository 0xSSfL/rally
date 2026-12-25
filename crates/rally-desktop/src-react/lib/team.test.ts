import { describe, expect, it } from "vitest";

import {
  claimState,
  dependencyState,
  expiryLabel,
  isNavigableSessionId,
  isTeamBoardEvent,
  normalizeFactorySnapshot,
  resolveRootSessionId,
  scopeTeamToRoot,
  summarizeBoard,
  type FactorySnapshot,
} from "./team";

const NOW = 1_700_000_000_000;

function snapshot(): FactorySnapshot {
  return normalizeFactorySnapshot({
    tasks: [
      { key: "k1", root: "ses_root", slug: "a", directory: "/w/a", branch: "feat/a", created: 1, createdBy: "ses_root" },
      { key: "k1", root: "ses_root", slug: "a-dupe", directory: "/w/a", branch: "", created: 1, createdBy: "" },
      { key: "k2", root: "ses_other", slug: "b", directory: "/w/b", branch: "", created: 1, createdBy: "" },
    ],
    claims: [
      // Same claim the open board lists: must not render twice.
      { key: "c1", root: "ses_root", path: "/w/a/src.rs", owner: "Ada", sessionID: "ses_ada", expires: NOW + 60_000 },
      { key: "c2", root: "ses_root", path: "/w/a/other.rs", owner: "Bo", sessionID: "ses_bo", expires: 1.8446744073709552e19 },
      { key: "c3", root: "ses_other", path: "/w/b/x.rs", owner: "Cy", sessionID: "ses_cy", expires: NOW + 60_000 },
    ],
    teamBoards: [
      {
        rootSessionId: "ses_root",
        generationId: "gen_old",
        status: "closed",
        revision: 3,
        tasks: [{ id: 9, title: "old", status: "complete", dependsOn: [], writeScopes: [], revision: 1, review: null }],
        claims: [],
        messages: [],
      },
      {
        rootSessionId: "ses_root",
        generationId: "gen_new",
        status: "open",
        revision: 7,
        tasks: [
          { id: 1, title: "done", status: "complete", dependsOn: [], writeScopes: ["src/"], revision: 2, review: { status: "approved", findings: [] } },
          { id: 2, title: "waiting", status: "pending", owner: "Ada", ownerSessionID: "ses_ada", dependsOn: [1, 3], writeScopes: [], revision: 1, review: { status: "blocked", findings: [{ id: "f1", severity: "high", status: "open", path: "src/lib.rs", line: 12, summary: "boom", reviewerSessionID: "[redacted]" }] } },
          { id: 3, title: "gone", status: "deleted", dependsOn: [], writeScopes: [], revision: 1, review: null },
        ],
        claims: [{ path: "/w/a/src.rs", owner: "Ada", sessionID: "ses_ada", expires: NOW + 60_000, taskId: 2 }],
        messages: [{ id: "m1", senderSessionID: "ses_root", targetSessionID: "ses_ada", state: "delivered", created: NOW }],
      },
      {
        rootSessionId: "ses_other",
        generationId: "gen_other",
        status: "open",
        revision: 1,
        tasks: [],
        claims: [],
        messages: [],
      },
    ],
  });
}

describe("normalizeFactorySnapshot", () => {
  it("tolerates null, missing and malformed payloads", () => {
    expect(normalizeFactorySnapshot(null)).toEqual({ tasks: [], claims: [], teamBoards: [] });
    expect(normalizeFactorySnapshot("nope")).toEqual({ tasks: [], claims: [], teamBoards: [] });
    const snap = normalizeFactorySnapshot({ teamBoards: [{ rootSessionId: "ses_x" }] });
    expect(snap.teamBoards[0]).toMatchObject({ status: "closed", tasks: [], claims: [], messages: [] });
  });

  it("keeps review findings and null reviews distinct", () => {
    const board = snapshot().teamBoards.find((candidate) => candidate.generationId === "gen_new")!;
    expect(board.tasks[0]!.review).toEqual({ status: "approved", findings: [] });
    expect(board.tasks[1]!.review?.status).toBe("blocked");
    expect(board.tasks[1]!.review?.findings[0]).toMatchObject({ severity: "high", line: 12 });
    expect(board.tasks[2]!.review).toBeNull();
  });
});

describe("scopeTeamToRoot", () => {
  it("scopes boards, worktrees and claims to the root, open first", () => {
    const scoped = scopeTeamToRoot(snapshot(), "ses_root");
    expect(scoped.boards.map((board) => board.generationId)).toEqual(["gen_new", "gen_old"]);
    expect(scoped.openBoards).toHaveLength(1);
    expect(scoped.closedBoards).toHaveLength(1);
    expect(scoped.worktrees.map((task) => task.slug)).toEqual(["a"]);
    expect(scoped.empty).toBe(false);
  });

  it("dedupes factory claims already listed on a board", () => {
    const scoped = scopeTeamToRoot(snapshot(), "ses_root");
    expect(scoped.factoryClaims.map((claim) => claim.path)).toEqual(["/w/a/other.rs"]);
  });

  it("reports empty for a root with no team", () => {
    expect(scopeTeamToRoot(snapshot(), "ses_nobody").empty).toBe(true);
  });
});

describe("summarizeBoard", () => {
  it("counts the open board only, excluding deleted, held claims live", () => {
    const scoped = scopeTeamToRoot(snapshot(), "ses_root");
    const summary = summarizeBoard(scoped.openBoards[0]!, scoped.factoryClaims, NOW);
    expect(summary).toEqual({
      tasks: 2,
      inProgress: 0,
      pending: 1,
      complete: 1,
      blocked: 1,
      claims: 2,
    });
  });
});

describe("dependencyState", () => {
  it("splits satisfied from blocked (missing or incomplete)", () => {
    const board = snapshot().teamBoards.find((candidate) => candidate.generationId === "gen_new")!;
    const byId = new Map(board.tasks.map((task) => [task.id, task]));
    expect(dependencyState(board.tasks[1]!, byId)).toEqual({ blockedBy: [3], satisfied: [1] });
  });
});

describe("claim expiry", () => {
  it("treats u64::MAX write-scope expiry as held, never a countdown", () => {
    const max = 1.8446744073709552e19;
    expect(claimState(max, NOW)).toBe("held");
    expect(expiryLabel(max, NOW)).toBe("held · no expiry");
    expect(expiryLabel(Number.POSITIVE_INFINITY, NOW)).toBe("held · no expiry");
  });

  it("labels live and expired claims sanely", () => {
    expect(expiryLabel(NOW + 4 * 60_000, NOW)).toBe("expires in 4m");
    expect(expiryLabel(NOW + 90 * 60_000, NOW)).toBe("expires in 1h 30m");
    expect(expiryLabel(NOW + 72 * 3_600_000, NOW)).toBe("expires in 3d");
    expect(expiryLabel(NOW - 1, NOW)).toBe("expired");
    expect(claimState(NOW - 1, NOW)).toBe("expired");
  });
});

describe("isNavigableSessionId", () => {
  it("rejects redacted and malformed ids", () => {
    expect(isNavigableSessionId("ses_abc123")).toBe(true);
    expect(isNavigableSessionId("[redacted]")).toBe(false);
    expect(isNavigableSessionId("")).toBe(false);
    expect(isNavigableSessionId(undefined)).toBe(false);
    expect(isNavigableSessionId("ses_ has space")).toBe(false);
  });
});

describe("resolveRootSessionId", () => {
  it("walks parentID ancestry to the root", async () => {
    const parents = new Map([
      ["ses_child", { id: "ses_child", parentID: "ses_mid" }],
      ["ses_mid", { id: "ses_mid", parentID: "ses_root" }],
      ["ses_root", { id: "ses_root", parentID: null }],
    ]);
    const root = await resolveRootSessionId(parents.get("ses_child")!, async (id) =>
      parents.get(id) ?? null,
    );
    expect(root).toBe("ses_root");
  });

  it("stops on cycles and missing parents", async () => {
    const cyclic = await resolveRootSessionId({ id: "ses_a", parentID: "ses_b" }, async () => ({
      id: "ses_b",
      parentID: "ses_a",
    }));
    expect(cyclic).toBe("ses_b");
    const missing = await resolveRootSessionId({ id: "ses_a", parentID: "ses_gone" }, async () => null);
    expect(missing).toBe("ses_gone");
  });
});

describe("isTeamBoardEvent", () => {
  it("only refreshes on team.board.updated for this root", () => {
    expect(isTeamBoardEvent("session.idle", {}, "ses_root")).toBe(false);
    expect(isTeamBoardEvent("team.board.updated", { data: { rootSessionID: "ses_root" } }, "ses_root")).toBe(true);
    expect(isTeamBoardEvent("team.board.updated", { data: { rootSessionID: "ses_other" } }, "ses_root")).toBe(false);
    expect(isTeamBoardEvent("team.board.updated", {}, "ses_root")).toBe(true);
  });
});
