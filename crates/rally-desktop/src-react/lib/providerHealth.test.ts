import { describe, expect, it } from "vitest";

import {
  failoverLine,
  healthForModel,
  parseFailoverNotice,
  parseProviderHealth,
  retryLabel,
} from "./providerHealth";

const NOW = 1_700_000_000_000;

describe("parseProviderHealth", () => {
  it("keeps sanitized rows and drops malformed ones", () => {
    const health = parseProviderHealth({
      generatedAt: NOW,
      failoverEnabled: true,
      chain: ["b/m2"],
      exclusiveChain: true,
      allowedProviders: ["opencode", "b"],
      freeOnly: true,
      maxCostPerMillion: 0,
      waitForReset: true,
      maxWaitMs: 7_200_000,
      records: [
        {
          providerID: "opencode",
          modelID: "deepseek",
          state: "quota_exhausted",
          available: false,
          retryAt: NOW + 3_600_000,
          remainingMs: 3_600_000,
          failures: 2,
          errorKind: "provider.free-limit",
          nextFallback: "b/m2",
        },
        { providerID: "x" },
        "junk",
      ],
      lastFailover: {
        at: NOW,
        fromProvider: "opencode",
        fromModel: "deepseek",
        toProvider: "nara",
        toModel: "glm",
        reason: "rate_limit",
        retryAt: NOW + 3_600_000,
      },
    });
    expect(health.records).toHaveLength(1);
    expect(health.records[0]?.quota).toBeUndefined();
    expect(health.records[0]?.nextFallback).toBe("b/m2");
    expect(health.lastFailover?.toModel).toBe("glm");
    expect(health.exclusiveChain).toBe(true);
    expect(health.allowedProviders).toEqual(["opencode", "b"]);
    expect(health.freeOnly).toBe(true);
    expect(health.waitForReset).toBe(true);
    expect(healthForModel(health, "opencode", "deepseek")?.state).toBe("quota_exhausted");
    expect(healthForModel(health, "opencode", "other")).toBeUndefined();
  });

  it("unknown payload is empty, not invented", () => {
    expect(parseProviderHealth(null).records).toEqual([]);
    expect(parseProviderHealth({ records: "no" }).records).toEqual([]);
  });
});

describe("retryLabel", () => {
  it("formats countdown and hides past/unknown", () => {
    expect(retryLabel(NOW + 42 * 60_000, NOW)).toContain("in 42m");
    expect(retryLabel(NOW + 185_000, NOW)).toContain("in 3m 05s");
    expect(retryLabel(NOW + 42_000, NOW)).toContain("in 42s");
    expect(retryLabel(NOW + 3_660_000, NOW)).toContain("in 1h 1m");
    expect(retryLabel(NOW - 1, NOW)).toBe("");
    expect(retryLabel(undefined, NOW)).toBe("");
  });
});

describe("parseFailoverNotice", () => {
  it("parses the structured synthetic and ignores others", () => {
    const event = parseFailoverNotice({
      type: "synthetic",
      metadata: {
        notice: "provider-failover",
        failover: {
          at: NOW,
          from_provider: "opencode",
          from_model: "deepseek",
          to_provider: "nara",
          to_model: "glm",
          reason: "rate_limit",
          error_kind: "provider.free-limit",
          retry_at: NOW + 3_600_000,
        },
      },
    });
    expect(event?.toModel).toBe("glm");
    expect(failoverLine(event!, NOW)).toContain("Switched opencode/deepseek → nara/glm · rate limit");
    expect(parseFailoverNotice({ type: "synthetic", metadata: { source: "subagent" } })).toBeNull();
    expect(parseFailoverNotice({ type: "user", metadata: { notice: "provider-failover" } })).toBeNull();
  });
});
