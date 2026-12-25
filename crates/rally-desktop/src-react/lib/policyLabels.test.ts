import { describe, expect, it } from "vitest";

import {
  APPROVAL_POLICIES,
  deriveEffectivePolicy,
  evaluateEffect,
  parsePermissionRules,
  SANDBOX_MODES,
  selectablePolicyAgents,
  type PermissionRuleLike,
} from "./policyLabels";

const rule = (
  action: string,
  resource: string,
  effect: PermissionRuleLike["effect"],
): PermissionRuleLike => ({ action, resource, effect });

/** `Agent::default_for` rules, as the server reports them for Build. */
const defaultRules = [
  rule("*", "*", "allow"),
  rule("read", "*.env", "ask"),
  rule("read", "*.env.*", "ask"),
  rule("read", "*.env.example", "allow"),
  rule("skill", "*@sha256:*", "ask"),
];

describe("policy label catalog", () => {
  it("uses the exact Codex labels, in order", () => {
    expect(SANDBOX_MODES.map((option) => option.value)).toEqual([
      "read-only",
      "workspace-write",
      "danger-full-access",
    ]);
    expect(APPROVAL_POLICIES.map((option) => option.value)).toEqual([
      "never",
      "on-request",
      "untrusted",
    ]);
  });

  it("explains every label and is honest that none is selectable here", () => {
    for (const option of [...SANDBOX_MODES, ...APPROVAL_POLICIES]) {
      expect(option.explanation.length).toBeGreaterThan(20);
      expect(option.rallyEquivalent.length).toBeGreaterThan(20);
      // No backend route writes permission config (only `shell`), so a
      // selectable switch would be a fake control.
      expect(option.selectable).toBe(false);
      expect(option.disabledReason).toContain("config file");
    }
  });
});

describe("evaluateEffect", () => {
  it("last matching rule wins; no match asks (permission::evaluate)", () => {
    const rules = [rule("*", "*", "allow"), rule("edit", "*", "deny"), rule("edit", "/plan/*", "allow")];
    expect(evaluateEffect("edit", "src/main.rs", rules)).toBe("deny");
    expect(evaluateEffect("edit", "/plan/notes.md", rules)).toBe("allow");
    expect(evaluateEffect("shell", "ls", rules)).toBe("allow");
    expect(evaluateEffect("shell", "ls", [])).toBe("ask");
    expect(evaluateEffect("read", "deploy.env", defaultRules)).toBe("ask");
    expect(evaluateEffect("read", ".env.example", defaultRules)).toBe("allow");
  });

  it("parses only well-formed rules from an untyped agent row", () => {
    expect(
      parsePermissionRules([
        { action: "edit", resource: "*", effect: "deny" },
        { action: "edit", resource: "*", effect: "sometimes" },
        { action: "edit" },
        "nope",
        null,
      ]),
    ).toEqual([rule("edit", "*", "deny")]);
    expect(parsePermissionRules(undefined)).toEqual([]);
  });
});

describe("deriveEffectivePolicy", () => {
  it("Build (default rules) is danger-full-access + on-request for flagged reads", () => {
    const policy = deriveEffectivePolicy({
      id: "build",
      permissions: [...defaultRules, rule("question", "*", "allow")],
    });
    expect(policy.known).toBe(true);
    expect(policy.sandbox).toBe("danger-full-access");
    expect(policy.sandboxExact).toBe(true);
    expect(policy.approval).toBe("on-request");
    expect(policy.reasons.join(" ")).toContain("read *.env");
  });

  it("Plan is read-only in intent but flagged inexact because shell can write", () => {
    const policy = deriveEffectivePolicy({
      id: "plan",
      permissions: [
        ...defaultRules,
        rule("question", "*", "allow"),
        rule("edit", "*", "deny"),
        rule("edit", "/home/u/.local/share/rally/plan/*", "allow"),
      ],
    });
    expect(policy.sandbox).toBe("read-only");
    expect(policy.sandboxExact).toBe(false);
    expect(policy.reasons.join(" ")).toContain("shell command can still write");
    expect(policy.probes.edit).toBe("deny");
  });

  it("a hard read-only agent (edit + shell denied, no asks) is exact read-only + never", () => {
    const policy = deriveEffectivePolicy({
      id: "reviewer-like",
      permissions: [
        rule("*", "*", "deny"),
        rule("read", "*", "allow"),
        rule("grep", "*", "allow"),
      ],
    });
    expect(policy.sandbox).toBe("read-only");
    expect(policy.sandboxExact).toBe(true);
    expect(policy.approval).toBe("never");
    expect(policy.approvalExact).toBe(true);
  });

  it("edit allowed with gated shell/outside access approximates workspace-write", () => {
    const policy = deriveEffectivePolicy({
      id: "custom",
      permissions: [
        rule("*", "*", "allow"),
        rule("external_directory", "*", "ask"),
        rule("shell", "*", "ask"),
        rule("shell", "git status *", "allow"),
      ],
    });
    expect(policy.sandbox).toBe("workspace-write");
    expect(policy.sandboxExact).toBe(false);
    // Shell asks except trusted commands: the untrusted pattern.
    expect(policy.approval).toBe("untrusted");
  });

  it("all-allow rules with no asks are danger-full-access + never", () => {
    const policy = deriveEffectivePolicy({
      id: "yolo",
      permissions: [rule("*", "*", "allow")],
    });
    expect(policy.sandbox).toBe("danger-full-access");
    expect(policy.approval).toBe("never");
  });

  it("unknown when the server reports no rules — never guesses a label", () => {
    const policy = deriveEffectivePolicy({ id: "mystery" });
    expect(policy.known).toBe(false);
    expect(policy.sandbox).toBeNull();
    expect(policy.approval).toBeNull();
  });
});

describe("selectablePolicyAgents", () => {
  it("keeps primary agents, drops subagents and hidden ones", () => {
    const agents = [
      { id: "build", mode: "primary" },
      { id: "plan", mode: "primary" },
      { id: "explore", mode: "subagent" },
      { id: "title", mode: "primary", hidden: true },
      { id: "custom" },
    ];
    expect(selectablePolicyAgents(agents).map((agent) => agent.id)).toEqual([
      "build",
      "plan",
      "custom",
    ]);
  });
});
