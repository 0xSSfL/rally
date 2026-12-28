import { describe, expect, it } from "vitest";

import {
  formatResetIn,
  isFreeModel,
  modelQuotaBadge,
  modelQuotaDetail,
  parseUsageLimits,
  quotaBadgeVisible,
} from "./usage";

const NOW = Date.UTC(2026, 11, 23, 12, 0, 0);
const IN_3H = NOW + 3 * 3_600_000;

describe("isFreeModel", () => {
  it("treats all-zero cost tiers as free", () => {
    expect(
      isFreeModel({ id: "m", cost: [{ input: 0, output: 0, cache: { read: 0, write: 0 } }] }),
    ).toBe(true);
  });

  it("treats any non-zero tier as paid, even when named free", () => {
    expect(isFreeModel({ id: "m-free", cost: [{ input: 0, output: 1 }] })).toBe(false);
    expect(
      isFreeModel({
        id: "m",
        cost: [
          { input: 0, output: 0 },
          { input: 2, output: 8 },
        ],
      }),
    ).toBe(false);
  });

  it("falls back to a standalone free token in id or name", () => {
    expect(isFreeModel({ id: "deepseek/deepseek-r1:free" })).toBe(true);
    expect(isFreeModel({ id: "glm-4.5-free" })).toBe(true);
    expect(isFreeModel({ id: "m", name: "Model (Free)" })).toBe(true);
    expect(isFreeModel({ id: "freedom-1" })).toBe(false);
    expect(isFreeModel({ id: "freeze" })).toBe(false);
    expect(isFreeModel({ id: "gpt-5" })).toBe(false);
  });
});

describe("parseUsageLimits", () => {
  it("degrades null/empty/malformed payloads to null", () => {
    expect(parseUsageLimits(null)).toBeNull();
    expect(parseUsageLimits({})).toBeNull();
    expect(parseUsageLimits({ go: { rolling: { percent: "x" } }, budgets: "no" })).toBeNull();
  });

  it("parses Go meters and budgets, dropping malformed rows", () => {
    const limits = parseUsageLimits({
      workspace: { id: "ws" },
      go: {
        rolling: { percent: 82, limited: false, resetsAt: IN_3H },
        weekly: { percent: 40, limited: false, resetsAt: IN_3H },
        monthly: { percent: 10, limited: false, resetsAt: IN_3H },
      },
      budgets: [
        {
          limit: 50,
          spent: 12.5,
          per: "model",
          coverage: "models",
          models: [{ providerID: "anthropic", modelID: "claude-x", name: "Claude X", spent: 5 }],
          resetsAt: IN_3H,
        },
        { limit: "bad" },
      ],
    });
    expect(limits?.go?.rolling.percent).toBe(82);
    expect(limits?.budgets).toHaveLength(1);
    expect(limits?.budgets[0]?.models[0]?.spent).toBe(5);
  });
});

describe("modelQuotaBadge", () => {
  const limits = parseUsageLimits({
    go: {
      rolling: { percent: 82, limited: false, resetsAt: IN_3H },
      weekly: { percent: 40, limited: false, resetsAt: IN_3H },
      monthly: { percent: 10, limited: false, resetsAt: IN_3H },
    },
    budgets: [
      {
        limit: 50,
        spent: 12.5,
        per: "model",
        coverage: "models",
        models: [{ providerID: "anthropic", modelID: "claude-x", name: "Claude X", spent: 5 }],
        resetsAt: IN_3H,
      },
    ],
  });

  it("shows the tightest Go meter for Go models", () => {
    const badge = modelQuotaBadge(
      { id: "glm", providerID: "opencode-go" },
      limits,
      NOW,
    );
    expect(badge?.label).toBe("Go 82% used · resets in 3h");
    expect(badge?.tone).toBe("warning");
  });

  it("shows per-model budget remaining for covered models", () => {
    const badge = modelQuotaBadge(
      { id: "claude-x", providerID: "anthropic" },
      limits,
      NOW,
    );
    expect(badge?.label).toBe("$45.00 left · resets in 3h");
  });

  it("never invents a free-tier number", () => {
    const badge = modelQuotaBadge(
      { id: "m:free", providerID: "opencode", cost: [{ input: 0, output: 0 }] },
      null,
      NOW,
    );
    expect(badge?.label).toBe("Free · limit unknown");
    expect(badge?.tone).toBe("free");
  });

  it("keeps free/ok quota as tooltip detail, chip only warning/danger", () => {
    const free = modelQuotaBadge(
      { id: "deepseek:free", providerID: "opencode", cost: [{ input: 0, output: 0 }] },
      null,
      NOW,
    );
    expect(quotaBadgeVisible(free)).toBe(false);
    expect(modelQuotaDetail("DeepSeek", free)).toContain(
      "DeepSeek — Free · limit unknown.",
    );
    expect(modelQuotaDetail("DeepSeek", free)).toContain(
      "does not report a remaining free-tier allowance",
    );
    expect(quotaBadgeVisible({ label: "x", title: "x", tone: "ok" })).toBe(false);
    expect(quotaBadgeVisible({ label: "x", title: "x", tone: "warning" })).toBe(true);
    expect(quotaBadgeVisible({ label: "x", title: "x", tone: "danger" })).toBe(true);
    expect(quotaBadgeVisible(null)).toBe(false);
    expect(modelQuotaDetail("GPT", null)).toBe("GPT");
  });

  it("shows nothing for a paid model with no reported limits", () => {
    expect(
      modelQuotaBadge({ id: "gpt-5", providerID: "openai", cost: [{ input: 1, output: 2 }] }, null, NOW),
    ).toBeNull();
  });
});

describe("formatResetIn", () => {
  it("formats minutes, hours and days", () => {
    expect(formatResetIn(NOW + 30 * 60_000, NOW)).toBe("resets in 30m");
    expect(formatResetIn(IN_3H, NOW)).toBe("resets in 3h");
    expect(formatResetIn(NOW + 5 * 86_400_000, NOW)).toBe("resets in 5d");
    expect(formatResetIn(NOW - 1, NOW)).toBe("reset due");
  });
});

import {
  buildUsageSummary,
  formatResetClock,
  ledgerRows,
  makeWindow,
  nextQuotaReset,
  quotaWindows,
} from "./usage";

describe("quotaWindows / nextQuotaReset / formatResetClock", () => {
  const limits = parseUsageLimits({
    go: {
      rolling: { percent: 62, limited: false, resetsAt: NOW + 94 * 60_000 },
      weekly: { percent: 31, limited: false, resetsAt: NOW + 3 * 86_400_000 },
      monthly: { percent: 100, limited: true, resetsAt: NOW + 19 * 86_400_000 },
    },
    budgets: [
      {
        limit: 20,
        spent: 6.4,
        per: "set",
        coverage: "models",
        models: [{ providerID: "anthropic", modelID: "claude-sonnet-4-5", name: "Claude Sonnet 4.5" }],
        resetsAt: NOW + 12 * 86_400_000,
      },
    ],
  });

  it("lists every reported window soonest-reset first with honest detail", () => {
    const windows = quotaWindows(limits);
    expect(windows.map((w) => w.id)).toEqual(["go-rolling", "go-weekly", "budget-0", "go-monthly"]);
    expect(windows[0]?.detail).toBe("62% used");
    expect(windows[2]?.detail).toContain("$13.60 left");
    expect(windows[2]?.percentUsed).toBeCloseTo(32);
    expect(windows[3]?.limited).toBe(true);
  });

  it("unknown limits stay unknown: no windows, no invented reset", () => {
    expect(quotaWindows(null)).toEqual([]);
    expect(nextQuotaReset(null, NOW)).toBeNull();
  });

  it("next reset skips windows already due", () => {
    expect(nextQuotaReset(limits, NOW)?.id).toBe("go-rolling");
    expect(nextQuotaReset(limits, NOW + 20 * 86_400_000)).toBeNull();
  });

  it("reset clock shows relative + absolute time", () => {
    const text = formatResetClock(NOW + 94 * 60_000, NOW);
    expect(text).toContain("resets in 2h");
    expect(text).toMatch(/Dec 23, \d{2}:\d{2}/);
  });
});

describe("ledgerRows", () => {
  it("keeps empty periods and accumulates running totals", () => {
    const now = new Date(NOW);
    const window = makeWindow(7, now);
    const session = (created: number, cost: number, input: number) =>
      ({
        id: `ses_${created}`,
        cost,
        time: { created, updated: created },
        model: { providerID: "opencode", id: "free-model" },
        tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
      }) as never;
    const summary = buildUsageSummary(
      [session(NOW - 2 * 86_400_000, 1.5, 1000), session(NOW, 0.5, 500), session(NOW, 0, 250)],
      window,
    );
    const rows = ledgerRows(summary, "day");
    expect(rows).toHaveLength(7);
    expect(rows.filter((r) => r.sessions === 0)).toHaveLength(5);
    const last = rows[rows.length - 1];
    expect(last?.sessions).toBe(2);
    expect(last?.cumulativeCostUsd).toBeCloseTo(2);
    expect(last?.cumulativeTokens).toBe(1750);
  });
});

describe("buildUsageSummary zero rows", () => {
  it("hides zero-token zero-cost providers/models but keeps the thread count", () => {
    const window = makeWindow(7, new Date(NOW));
    const base = { cost: 0, time: { created: NOW, updated: NOW } };
    const summary = buildUsageSummary(
      [
        // No model recorded, no usage: the "Unknown · 1 thread · 0" row.
        { id: "ses_unknown", ...base } as never,
        {
          id: "ses_real",
          ...base,
          model: { providerID: "opencode", id: "big-model" },
          tokens: { input: 32_000_000, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
        } as never,
        // Cost without tokens is real usage and stays visible.
        {
          id: "ses_cost",
          ...base,
          cost: 1.25,
          model: { providerID: "anthropic", id: "paid-model" },
        } as never,
      ],
      window,
    );
    expect(summary.sessions).toBe(3);
    expect(summary.providers.map((p) => p.label)).toEqual(["OpenCode Zen", "Anthropic"]);
    expect(summary.models.map((m) => m.label)).toEqual(["big-model", "paid-model"]);
  });
});
