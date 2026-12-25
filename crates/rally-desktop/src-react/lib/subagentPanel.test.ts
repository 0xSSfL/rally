import { describe, expect, it } from "vitest";

import {
  autoExpandChildren,
  childrenSummary,
  childrenSummaryLabel,
  effectiveChildrenOpen,
  sidebarChildStatus,
  subagentBannerHint,
  type ChildSessionLike,
} from "./subagentPanel";

const working: ChildSessionLike = { id: "ses_work", time: { busy: 200, idle: 100 } };
const done: ChildSessionLike = {
  id: "ses_done",
  time: { busy: 100, idle: 200 },
  outcome: "succeeded",
};
const failed: ChildSessionLike = {
  id: "ses_fail",
  time: { busy: 100, idle: 200 },
  outcome: "failed",
};
const cancelled: ChildSessionLike = {
  id: "ses_cancel",
  time: { busy: 100, idle: 200 },
  outcome: "interrupted",
};
const quiet: ChildSessionLike = { id: "ses_quiet", time: { busy: 100, idle: 200 } };

describe("sidebarChildStatus", () => {
  it("is working while the turn runs (busy newer than idle)", () => {
    expect(sidebarChildStatus(working, false)).toBe("working");
    expect(sidebarChildStatus({ time: { busy: 200 } }, false)).toBe("working");
  });

  it("waiting wins over working: a blocked child needs the user", () => {
    expect(sidebarChildStatus(working, true)).toBe("waiting");
    expect(sidebarChildStatus(done, true)).toBe("waiting");
  });

  it("maps the server outcome wire values once the turn is over", () => {
    expect(sidebarChildStatus(done, false)).toBe("done");
    expect(sidebarChildStatus(failed, false)).toBe("failed");
    expect(sidebarChildStatus(cancelled, false)).toBe("cancelled");
  });

  it("a follow-up turn after a finished outcome is working again", () => {
    expect(sidebarChildStatus({ ...done, time: { busy: 300, idle: 200 } }, false)).toBe(
      "working",
    );
  });

  it("no signal stays unknown — never guessed done", () => {
    expect(sidebarChildStatus(quiet, false)).toBe("unknown");
    expect(sidebarChildStatus({}, false)).toBe("unknown");
    expect(sidebarChildStatus({ outcome: "something-new" }, false)).toBe("unknown");
  });
});

describe("childrenSummary", () => {
  it("counts every status, waiting from the needs-you set", () => {
    const summary = childrenSummary([working, done, failed, cancelled, quiet], new Set());
    expect(summary).toEqual({
      total: 5,
      working: 1,
      waiting: 0,
      done: 1,
      failed: 1,
      cancelled: 1,
      unknown: 1,
    });
    expect(childrenSummary([working, done], new Set(["ses_work"]))).toMatchObject({
      working: 0,
      waiting: 1,
      done: 1,
    });
    // A plain id array works too.
    expect(childrenSummary([working], ["ses_work"]).waiting).toBe(1);
  });

  it("labels omit zero parts and unknown, keeping the total", () => {
    expect(childrenSummaryLabel(childrenSummary([working, done, done], new Set()))).toBe(
      "3 subagents · 1 working · 2 done",
    );
    expect(childrenSummaryLabel(childrenSummary([failed], new Set()))).toBe(
      "1 subagent · 1 failed",
    );
    expect(childrenSummaryLabel(childrenSummary([quiet, quiet], new Set()))).toBe("2 subagents");
    expect(
      childrenSummaryLabel(childrenSummary([working], new Set(["ses_work"]))),
    ).toBe("1 subagent · 1 waiting");
  });
});

describe("autoExpandChildren", () => {
  const kids = (statuses: Array<"working" | "done" | "waiting" | "unknown">) =>
    statuses.map((status, index) => ({ id: `ses_k${index}`, status }));

  it("expands when the parent thread is open", () => {
    expect(
      autoExpandChildren({ parentId: "ses_p", openThreadId: "ses_p", children: kids(["done"]) }),
    ).toBe(true);
  });

  it("expands when one of the children is the open thread", () => {
    expect(
      autoExpandChildren({ parentId: "ses_p", openThreadId: "ses_k1", children: kids(["done", "done"]) }),
    ).toBe(true);
  });

  it("expands while any child works or waits, wherever the user is", () => {
    expect(
      autoExpandChildren({ parentId: "ses_p", openThreadId: "ses_other", children: kids(["done", "working"]) }),
    ).toBe(true);
    expect(autoExpandChildren({ parentId: "ses_p", children: kids(["waiting"]) })).toBe(true);
  });

  it("quiet finished children stay collapsed", () => {
    expect(
      autoExpandChildren({ parentId: "ses_p", openThreadId: "ses_other", children: kids(["done", "unknown"]) }),
    ).toBe(false);
    expect(autoExpandChildren({ parentId: "ses_p", children: [] })).toBe(false);
  });
});

describe("effectiveChildrenOpen", () => {
  it("override wins both ways", () => {
    expect(effectiveChildrenOpen({ prefOpen: false, autoOpen: true, override: "closed" })).toBe(false);
    expect(effectiveChildrenOpen({ prefOpen: true, autoOpen: false, override: "closed" })).toBe(false);
    expect(effectiveChildrenOpen({ prefOpen: false, autoOpen: false, override: "open" })).toBe(true);
  });

  it("without an override, preference or auto-expansion opens", () => {
    expect(effectiveChildrenOpen({ prefOpen: true, autoOpen: false })).toBe(true);
    expect(effectiveChildrenOpen({ prefOpen: false, autoOpen: true })).toBe(true);
    expect(effectiveChildrenOpen({ prefOpen: false, autoOpen: false })).toBe(false);
  });
});

describe("subagentBannerHint", () => {
  it("live while working or waiting, finished for terminal outcomes", () => {
    expect(subagentBannerHint("working")).toContain("Live");
    expect(subagentBannerHint("waiting")).toContain("Live");
    expect(subagentBannerHint("done")).toContain("Finished");
    expect(subagentBannerHint("failed")).toContain("Finished");
    expect(subagentBannerHint("cancelled")).toContain("Finished");
    expect(subagentBannerHint("unknown")).toBe("Transcript below.");
  });
});
