/**
 * Settings → Permissions: Codex-style policy labels for rally agents.
 *
 * Shows the exact sandbox-mode labels (read-only / workspace-write /
 * danger-full-access) and approval-policy labels (never / on-request /
 * untrusted), what each means in plain language, what it corresponds to in
 * rally (plan/build agents + ordered allow/ask/deny permission rules), and
 * the effective labels derived from the selected agent's real rules as
 * reported by `GET /api/agent` (lib/policyLabels.ts).
 *
 * The agent picker is selectable — inspecting another agent is real. The
 * policy options themselves are disabled: no server route writes permission
 * config yet (PATCH /api/experimental/config accepts `shell` only), so
 * changing policy means editing rally's config file. The bash sandbox jail
 * is separate and lives in Settings → Environments.
 */
import { useMemo, useState } from "react";

import { listAgents } from "../../lib/api";
import { useRemote } from "../../lib/hooks";
import {
  APPROVAL_POLICIES,
  deriveEffectivePolicy,
  SANDBOX_MODES,
  selectablePolicyAgents,
  type PolicyOption,
} from "../../lib/policyLabels";
import { Badge, Card, Select } from "../ui";

function OptionList<T extends string>({
  name,
  options,
  current,
  currentExact,
}: {
  name: string;
  options: readonly PolicyOption<T>[];
  current: T | null;
  currentExact: boolean;
}) {
  return (
    <div className="flex flex-col divide-y divide-border" role="radiogroup" aria-label={name}>
      {options.map((option) => {
        const isCurrent = current === option.value;
        return (
          <label
            key={option.value}
            className={`flex gap-3 py-3 ${isCurrent ? "" : "opacity-80"}`}
          >
            <input
              type="radio"
              name={name}
              value={option.value}
              checked={isCurrent}
              disabled={!option.selectable}
              readOnly
              className="mt-1 shrink-0 accent-current"
              aria-label={`${option.value}${isCurrent ? " (current effective)" : ""}`}
            />
            <span className="min-w-0 flex-1">
              <span className="flex flex-wrap items-center gap-2">
                <code className="text-sm font-medium text-foreground">{option.value}</code>
                {isCurrent && (
                  <Badge tone="accent">
                    {currentExact ? "Current effective" : "Closest match — approximate"}
                  </Badge>
                )}
                {!option.selectable && <Badge tone="muted">Not selectable here</Badge>}
              </span>
              <span className="mt-1 block text-sm leading-relaxed text-muted">
                {option.explanation}
              </span>
              <span className="mt-1 block text-sm leading-relaxed text-muted">
                <span className="text-foreground">In rally: </span>
                {option.rallyEquivalent}
              </span>
              {!option.selectable && option.disabledReason && (
                <span className="mt-1 block text-11 leading-relaxed text-muted">
                  {option.disabledReason}
                </span>
              )}
            </span>
          </label>
        );
      })}
    </div>
  );
}

export function PolicySettings() {
  const { data: agents, loading } = useRemote(listAgents, [], []);
  const selectable = useMemo(() => selectablePolicyAgents(agents), [agents]);
  const [pickedId, setPickedId] = useState<string>("");
  // The server lists the default agent first; fall back to it until picked.
  const agent =
    selectable.find((entry) => entry.id === pickedId) ?? selectable[0] ?? null;
  const policy = useMemo(
    () => (agent ? deriveEffectivePolicy(agent) : null),
    [agent],
  );

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Effective policy"
        description="Derived from the agent's real permission rules (allow / ask / deny, last match wins), using the Codex labels. Approximate matches say so — rally enforces rules, and the bash sandbox jail (Settings → Environments) is a separate shell-only layer."
      >
        {loading && selectable.length === 0 ? (
          <p className="py-6 text-center text-sm text-muted">Checking agents…</p>
        ) : !agent || !policy ? (
          <p className="py-6 text-center text-sm text-muted">
            No selectable agents reported by the server, so there is no effective
            policy to show. The label meanings below still apply once an agent exists.
          </p>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-3">
              <label className="flex items-center gap-2 text-sm text-foreground">
                Agent
                <Select
                  value={agent.id}
                  onChange={(event) => setPickedId(event.currentTarget.value)}
                  aria-label="Agent to inspect"
                >
                  {selectable.map((entry) => (
                    <option key={entry.id} value={entry.id}>
                      {entry.name ?? entry.id}
                      {entry.name && entry.name !== entry.id ? ` (${entry.id})` : ""}
                    </option>
                  ))}
                </Select>
              </label>
              {policy.known ? (
                <>
                  <Badge tone="accent">
                    sandbox: {policy.sandbox}
                    {policy.sandboxExact ? "" : " (approx.)"}
                  </Badge>
                  <Badge tone="accent">
                    approval: {policy.approval}
                    {policy.approvalExact ? "" : " (approx.)"}
                  </Badge>
                </>
              ) : (
                <Badge tone="muted">policy unknown — no rules reported</Badge>
              )}
            </div>
            <ul className="mt-3 list-disc space-y-1 pl-5 text-sm leading-relaxed text-muted">
              {policy.reasons.map((reason) => (
                <li key={reason}>{reason}</li>
              ))}
            </ul>
            {policy.known && (
              <p className="mt-3 text-11 text-muted">
                Probes (general case): edit = {policy.probes.edit} · shell ={" "}
                {policy.probes.shell} · read = {policy.probes.read} ·
                external_directory = {policy.probes.externalDirectory}. Narrow
                exceptions (a writable plan folder, an <code>.env</code> ask) do
                not flip the label; they are noted above.
              </p>
            )}
            <p className="mt-3 text-sm leading-relaxed text-muted">
              To change policy today, edit rally's config file:{" "}
              <code>default_agent</code> picks the agent new threads start with
              (Plan ≈ read-only, Build ≈ danger-full-access), and{" "}
              <code>permissions</code> rules set allow / ask / deny per action.
              There is no in-app write for this yet, so the options below are
              shown disabled rather than as fake switches.
            </p>
          </>
        )}
      </Card>

      <Card
        title="Sandbox mode"
        description="How far the agent can reach: read-only, workspace-write, or danger-full-access."
      >
        <OptionList
          name="sandbox-mode"
          options={SANDBOX_MODES}
          current={policy?.sandbox ?? null}
          currentExact={policy?.sandboxExact ?? false}
        />
      </Card>

      <Card
        title="Approval policy"
        description="When the agent stops and asks you: never, on-request, or untrusted."
      >
        <OptionList
          name="approval-policy"
          options={APPROVAL_POLICIES}
          current={policy?.approval ?? null}
          currentExact={policy?.approvalExact ?? false}
        />
      </Card>
    </div>
  );
}
