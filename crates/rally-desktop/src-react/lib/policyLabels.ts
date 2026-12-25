/**
 * Codex-style policy labels mapped onto rally's agent + permission model.
 *
 * Codex names two independent knobs:
 *   sandbox mode:    read-only | workspace-write | danger-full-access
 *   approval policy: never | on-request | untrusted
 *
 * Rally has no such config keys. The equivalent behaviour today comes from
 * (a) which agent a thread runs — built-ins `plan` (edit denied except the
 * plan scratch dir) and `build` (the default) — and (b) that agent's ordered
 * permission rules (`allow | ask | deny` per action/resource, last match
 * wins, no match = ask; see rally-core `permission::evaluate`), which the
 * user edits in rally's config file (`permissions`, per-agent overrides,
 * `default_agent`). The bash sandbox jail is a separate, shell-only layer
 * (Settings → Environments); these labels describe the permission effect,
 * not the jail.
 *
 * So this module only *derives* the closest label from the agent the server
 * reports (`GET /api/agent` carries each agent's rules) and says plainly
 * when the match is approximate. Nothing here writes config: the server's
 * only config-write route (`PATCH /api/experimental/config`) accepts
 * `shell` only, so the options render disabled with that reason instead of
 * pretending to be switches.
 */

export type SandboxMode = "read-only" | "workspace-write" | "danger-full-access";
export type ApprovalPolicy = "never" | "on-request" | "untrusted";
export type PermissionEffect = "allow" | "ask" | "deny";

export interface PermissionRuleLike {
  action: string;
  resource: string;
  effect: PermissionEffect;
}

/** The slice of an agent row (`GET /api/agent`) the mapping reads. */
export interface PolicyAgentLike {
  id: string;
  name?: string;
  mode?: string;
  hidden?: boolean;
  permissions?: unknown;
}

export interface PolicyOption<T extends string> {
  /** Exact Codex label, shown verbatim. */
  value: T;
  /** Plain-language meaning of the label. */
  explanation: string;
  /** What the label corresponds to in rally today. */
  rallyEquivalent: string;
  /** Whether picking it here can change backend config. */
  selectable: boolean;
  /** Why not, when `selectable` is false. */
  disabledReason?: string;
}

const NO_CONFIG_WRITE =
  "Not selectable here yet — rally has no server route to write permission config (only `shell` is writable). Change it in rally's config file (`permissions` / `default_agent`), then reload.";

export const SANDBOX_MODES: readonly PolicyOption<SandboxMode>[] = [
  {
    value: "read-only",
    explanation:
      "The agent can look around — read files, search, run read-only commands — but cannot change anything.",
    rallyEquivalent:
      "Closest rally setup: the Plan agent, whose rules deny the `edit` action (every file write) except its plan scratch folder. Shell is still permission-gated, not jailed by this label.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
  {
    value: "workspace-write",
    explanation:
      "The agent can edit files inside the workspace and run commands there, but reaching outside the workspace needs approval.",
    rallyEquivalent:
      "Rally has no built-in agent with exactly this shape. It is what you get from custom rules: `edit` allowed, `external_directory` set to ask or deny, and `shell` set to ask. The bash sandbox jail (Settings → Environments) is the shell-side half of this idea.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
  {
    value: "danger-full-access",
    explanation:
      "No sandbox at all: the agent can read, write and run commands anywhere your user account can, without being fenced into the workspace.",
    rallyEquivalent:
      "Closest rally setup: the Build agent with its default rules (`*` allowed). Only narrow exceptions still ask — reading `.env` files and versioned skills.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
];

export const APPROVAL_POLICIES: readonly PolicyOption<ApprovalPolicy>[] = [
  {
    value: "never",
    explanation:
      "The agent never stops to ask. Anything the rules do not allow is simply refused and the agent has to work around it.",
    rallyEquivalent:
      "Rally rules with no `ask` in them: every action is `allow` or `deny`, so no permission card ever appears.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
  {
    value: "on-request",
    explanation:
      "The agent works freely inside its sandbox and asks you only when it wants to step outside it or do something the rules flag.",
    rallyEquivalent:
      "Rally's `ask` rules: most things are allowed, and the flagged ones (for example reading `.env`, or a custom `ask` rule) pop the permission card — Allow once / Always / Deny.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
  {
    value: "untrusted",
    explanation:
      "Only commands known to be safe run on their own; anything else needs your approval first.",
    rallyEquivalent:
      "Rally rules where `shell` asks by default but specific trusted commands are allowed (for example `git status *` allowed, `shell *` set to ask). Saved “Always” approvals become trusted commands too.",
    selectable: false,
    disabledReason: NO_CONFIG_WRITE,
  },
];

/** Validate the untyped `permissions` field of an agent row. */
export function parsePermissionRules(value: unknown): PermissionRuleLike[] {
  if (!Array.isArray(value)) return [];
  const rules: PermissionRuleLike[] = [];
  for (const entry of value) {
    if (entry === null || typeof entry !== "object") continue;
    const { action, resource, effect } = entry as Record<string, unknown>;
    if (
      typeof action === "string" &&
      typeof resource === "string" &&
      (effect === "allow" || effect === "ask" || effect === "deny")
    ) {
      rules.push({ action, resource, effect });
    }
  }
  return rules;
}

/** `*` glob, mirroring rally-core's wildcard matcher closely enough for probes. */
function wildcardMatches(value: string, pattern: string): boolean {
  const source = pattern
    .split("*")
    .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
    .join(".*");
  return new RegExp(`^${source}$`).test(value);
}

/**
 * Effective effect for one action/resource: last matching rule wins, and a
 * position no rule mentions asks — exactly `permission::evaluate`.
 */
export function evaluateEffect(
  action: string,
  resource: string,
  rules: readonly PermissionRuleLike[],
): PermissionEffect {
  for (let index = rules.length - 1; index >= 0; index -= 1) {
    const rule = rules[index];
    if (wildcardMatches(action, rule.action) && wildcardMatches(resource, rule.resource)) {
      return rule.effect;
    }
  }
  return "ask";
}

export interface EffectivePolicy {
  agentId: string;
  /** False when the server row carried no usable rules — labels are unknown. */
  known: boolean;
  sandbox: SandboxMode | null;
  approval: ApprovalPolicy | null;
  /** True only when the rules match the label's meaning without caveats. */
  sandboxExact: boolean;
  approvalExact: boolean;
  /** Why these labels, and where rally differs from the Codex meaning. */
  reasons: string[];
  /** Probe results the derivation used, for display. */
  probes: Record<"edit" | "shell" | "read" | "externalDirectory", PermissionEffect>;
}

/**
 * Derive the closest Codex labels for one agent from its permission rules.
 *
 * Probes use resource `*` (the general case), so a narrow exception such as
 * Plan's writable plan folder or Build's `.env` ask does not flip the label;
 * those exceptions are reported in `reasons` and clear the exact flag.
 */
export function deriveEffectivePolicy(agent: PolicyAgentLike): EffectivePolicy {
  const rules = parsePermissionRules(agent.permissions);
  const probes = {
    edit: evaluateEffect("edit", "*", rules),
    shell: evaluateEffect("shell", "*", rules),
    read: evaluateEffect("read", "*", rules),
    externalDirectory: evaluateEffect("external_directory", "*", rules),
  };
  if (rules.length === 0) {
    return {
      agentId: agent.id,
      known: false,
      sandbox: null,
      approval: null,
      sandboxExact: false,
      approvalExact: false,
      reasons: [
        "The server did not report permission rules for this agent, so its effective policy cannot be derived here.",
      ],
      probes,
    };
  }

  const reasons: string[] = [];

  // --- Sandbox mode -------------------------------------------------------
  let sandbox: SandboxMode;
  let sandboxExact = true;
  if (probes.edit === "deny" && probes.shell !== "allow") {
    sandbox = "read-only";
    reasons.push("File writes (`edit`) are denied and shell is not freely allowed.");
    if (probes.shell === "ask") {
      sandboxExact = false;
      reasons.push("Shell commands can still be approved one by one, and an approved command can write — so this is read-only by default, not by jail.");
    }
  } else if (probes.edit === "deny") {
    // Plan agent: writes denied, but shell runs freely and shell can write.
    sandbox = "read-only";
    sandboxExact = false;
    reasons.push(
      "File writes (`edit`) are denied, which is the read-only intent — but shell is allowed and a shell command can still write files, so this is not a hard read-only jail.",
    );
  } else if (probes.edit === "allow" && probes.shell === "allow" && probes.externalDirectory === "allow") {
    sandbox = "danger-full-access";
    reasons.push("Edits, shell and directories outside the workspace are all allowed — nothing fences this agent in.");
  } else if (probes.edit === "allow") {
    sandbox = "workspace-write";
    sandboxExact = false;
    reasons.push(
      "Edits are allowed, but shell and/or outside-workspace access is gated. Rally enforces this with permission rules, not a filesystem jail, so it approximates workspace-write rather than guaranteeing it.",
    );
  } else {
    // edit === ask: every write needs approval first.
    sandbox = "workspace-write";
    sandboxExact = false;
    reasons.push("Every file write asks first, so writes happen only with your approval — closest to workspace-write, but stricter.");
  }

  // --- Approval policy ----------------------------------------------------
  const askRules = rules.filter((rule) => rule.effect === "ask");
  const trustedShell = rules.some(
    (rule) => rule.action === "shell" && rule.resource !== "*" && rule.effect === "allow",
  );
  let approval: ApprovalPolicy;
  let approvalExact = true;
  if (probes.shell === "ask" && trustedShell) {
    approval = "untrusted";
    reasons.push("Shell asks by default, with specific trusted commands allowed — the untrusted pattern.");
  } else if (askRules.length === 0) {
    approval = "never";
    reasons.push("No rule says `ask`, so this agent never stops for approval; denied actions are just refused.");
  } else {
    approval = "on-request";
    const flagged = [...new Set(askRules.map((rule) => `${rule.action} ${rule.resource}`))];
    reasons.push(
      `Most work runs without asking; these flagged cases pop the permission card: ${flagged.join(", ")}.`,
    );
    if (probes.edit === "ask" || probes.shell === "ask") {
      approvalExact = false;
      reasons.push("That includes everyday edits or shell commands, so it asks more often than Codex's on-request.");
    }
  }

  return {
    agentId: agent.id,
    known: true,
    sandbox,
    approval,
    sandboxExact,
    approvalExact,
    reasons,
    probes,
  };
}

/** Agents a user can pick for a thread (mirrors `Agent::selectable`). */
export function selectablePolicyAgents<T extends PolicyAgentLike>(agents: readonly T[]): T[] {
  return agents.filter((agent) => agent.mode !== "subagent" && !agent.hidden);
}
