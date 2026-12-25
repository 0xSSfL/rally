/**
 * Settings → Environments → Bash sandbox.
 *
 * Always on by default; activation is not a GUI toggle (advanced config
 * opt-out only). Server-owned state (`GET/POST /api/rally/sandbox`):
 * every policy edit only renders after
 * the server confirms, and a load failure renders an honest error with
 * retry instead of a guessed "off". Network is deny-by-default with
 * allowed/denied domain editors (exact host or `*.domain`), allowed
 * local ports, SSH-agent and auto-allow-bash toggles with explicit
 * warnings, and the Landlock availability badge. Bubblewrap-unavailable
 * is a visible warning (default-on falls back unsandboxed loudly,
 * explicit-on is fail-closed), and the fallback / allowlist /
 * terminal-tabs-excluded limits are stated next to the status, not
 * buried in docs.
 */
import { useCallback, useEffect, useState, type FormEvent } from "react";

import { errorMessage } from "../lib/api";
import {
  getSandboxState,
  SANDBOX_AUTO_ALLOW_WARNING,
  SANDBOX_CHANGED_EVENT,
  SANDBOX_EXPLANATION,
  SANDBOX_NOTES,
  SANDBOX_SSH_WARNING,
  sandboxExplicit,
  sandboxUnavailableWarning,
  updateSandbox,
  validateDomainPattern,
  validateLocalPort,
  type SandboxPatch,
  type SandboxState,
} from "../lib/sandbox";
import { Icon } from "./icons";
import { Badge, Button, Card, Row, TextInput, Toggle } from "./ui";

type SavingKey = "allowedDomains" | "deniedDomains" | "allowLocalPorts" | "allowSshAgent" | "autoAllowBash";

export function SandboxSettings() {
  const [state, setState] = useState<SandboxState | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState<SavingKey | null>(null);
  const [error, setError] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      setState(await getSandboxState());
    } catch (cause) {
      setState(null);
      setError(errorMessage(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    const onChanged = (event: Event) => {
      const detail = (event as CustomEvent<SandboxState>).detail;
      if (detail) setState(detail);
    };
    window.addEventListener(SANDBOX_CHANGED_EVENT, onChanged);
    return () => window.removeEventListener(SANDBOX_CHANGED_EVENT, onChanged);
  }, [load]);

  /** Server-confirmed update: state changes only from the response. */
  const save = useCallback(
    async (key: SavingKey, patch: SandboxPatch, what: string): Promise<boolean> => {
      if (saving) return false;
      setSaving(key);
      setError("");
      try {
        setState(await updateSandbox(patch));
        return true;
      } catch (cause) {
        setError(`Could not save ${what}: ${errorMessage(cause)}`);
        return false;
      } finally {
        setSaving(null);
      }
    },
    [saving],
  );

  const warning = state ? sandboxUnavailableWarning(state) : null;

  return (
    <Card
      title="Bash sandbox"
      description="Run agent shell commands in a bubblewrap locked room. Always on by default — there is no activate/deactivate switch here; only advanced config can opt out. Needs bubblewrap (bwrap): without it, the default falls back to running unsandboxed with a loud warning, while an explicit advanced-config enable is fail-closed and refuses instead. Applies to agent, automation and subagent shell commands on this machine."
    >
      <p className="flex items-start gap-2 text-sm leading-relaxed text-muted">
        <Icon name="shield" className="mt-0.5 size-4 shrink-0 text-muted" />
        <span>{SANDBOX_EXPLANATION}</span>
      </p>

      {loading ? (
        <p role="status" className="mt-3 text-sm text-muted">
          Checking sandbox status…
        </p>
      ) : state ? (
        <>
          <Row
            label="Sandbox agent shell commands"
            hint={
              state.enabled
                ? state.bwrapAvailable
                  ? state.allowedDomains.length > 0
                    ? `On — workspace-only writes; network limited to ${state.allowedDomains.length} allowed domain${state.allowedDomains.length === 1 ? "" : "s"}.`
                    : "On — workspace-only writes; no network domains allowed yet."
                  : sandboxExplicit(state)
                    ? "On (explicitly), but bubblewrap is unavailable — commands are refused (fail-closed)."
                    : "On by default, but bubblewrap is unavailable — commands run UNSANDBOXED with a warning. Install bubblewrap for the jail."
                : "Off by advanced config opt-out, so agent shell commands run with your normal user access. Remove that opt-out to return to the always-on default. The lists below apply once it is on."
            }
          >
            <Badge tone={state.enabled && state.bwrapAvailable ? "accent" : "muted"}>
              {state.enabled ? (state.bwrapAvailable ? "Sandboxed" : "Unavailable") : "Off"}
            </Badge>
          </Row>

          <Row
            label="Landlock"
            hint={
              state.landlockAvailable
                ? "Kernel Landlock is available as an extra filesystem restriction layer inside the sandbox."
                : "Kernel Landlock is not available on this machine; bubblewrap still provides the sandbox."
            }
          >
            <Badge tone={state.landlockAvailable ? "accent" : "muted"}>
              {state.landlockAvailable ? "Available" : "Unavailable"}
            </Badge>
          </Row>

          <DomainListEditor
            label="Allowed domains"
            hint="Exact host (github.com) or wildcard (*.github.com). Everything not listed is blocked and offered to you as an allow/deny card."
            emptyText="No domains allowed — sandboxed commands have no network access."
            values={state.allowedDomains}
            saving={saving === "allowedDomains"}
            disabled={saving !== null}
            onChange={(next) => save("allowedDomains", { allowedDomains: next }, "allowed domains")}
          />
          <DomainListEditor
            label="Denied domains"
            hint="Always blocked, even when an allowed pattern above would match."
            emptyText="No denied domains."
            values={state.deniedDomains}
            saving={saving === "deniedDomains"}
            disabled={saving !== null}
            onChange={(next) => save("deniedDomains", { deniedDomains: next }, "denied domains")}
          />
          <PortListEditor
            values={state.allowLocalPorts}
            saving={saving === "allowLocalPorts"}
            disabled={saving !== null}
            onChange={(next) => save("allowLocalPorts", { allowLocalPorts: next }, "allowed local ports")}
          />

          <Row
            label="Allow SSH agent"
            hint="Let sandboxed commands use your SSH agent (e.g. git push over SSH)."
          >
            <Toggle
              label="Allow SSH agent"
              checked={state.allowSshAgent}
              onChange={(value) => void save("allowSshAgent", { allowSshAgent: value }, "the SSH agent setting")}
            />
          </Row>
          {state.allowSshAgent && <WarningNote>{SANDBOX_SSH_WARNING}</WarningNote>}

          <Row
            label="Auto-allow bash"
            hint="Run agent bash commands without a permission prompt (still sandboxed)."
          >
            <Toggle
              label="Auto-allow bash"
              checked={state.autoAllowBash}
              onChange={(value) => void save("autoAllowBash", { autoAllowBash: value }, "the auto-allow setting")}
            />
          </Row>
          {state.autoAllowBash && <WarningNote>{SANDBOX_AUTO_ALLOW_WARNING}</WarningNote>}

          {saving && (
            <p role="status" className="mt-2 text-sm text-muted">
              Saving…
            </p>
          )}
          {warning && (
            <p
              role="alert"
              className="mt-3 flex items-start gap-2 rounded-lg border border-danger/40 bg-danger/10 px-3 py-2 text-sm leading-relaxed text-danger"
            >
              <Icon name="alertTriangle" className="mt-0.5 size-4 shrink-0" />
              <span>{warning}</span>
            </p>
          )}
          {state.bwrapAvailable && state.detail.trim() && (
            <p className="mt-3 text-sm text-muted">{state.detail}</p>
          )}
        </>
      ) : (
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <p role="alert" className="text-sm text-danger">
            Could not load the sandbox status{error ? `: ${error}` : ""}. The controls are
            hidden rather than guessing whether commands are sandboxed.
          </p>
          <Button size="xs" variant="secondary" onClick={() => void load()}>
            Retry
          </Button>
        </div>
      )}

      {state && error && (
        <p role="alert" className="mt-3 text-sm text-danger">
          {error}
        </p>
      )}

      <ul className="mt-3 list-disc space-y-1.5 pl-5 text-sm leading-relaxed text-muted">
        {SANDBOX_NOTES.map((note) => (
          <li key={note}>{note}</li>
        ))}
      </ul>
    </Card>
  );
}

function WarningNote({ children }: { children: string }) {
  return (
    <p
      role="alert"
      className="mt-2 flex items-start gap-2 rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-sm leading-relaxed text-warning"
    >
      <Icon name="alertTriangle" className="mt-0.5 size-4 shrink-0" />
      <span>{children}</span>
    </p>
  );
}

function Chip({ label, removeLabel, disabled, onRemove }: {
  label: string;
  removeLabel: string;
  disabled: boolean;
  onRemove: () => void;
}) {
  return (
    <span className="inline-flex items-center gap-1 rounded-md border border-border bg-canvas py-0.5 pl-2 pr-1 font-mono text-xs text-foreground">
      {label}
      <button
        type="button"
        aria-label={removeLabel}
        title={removeLabel}
        disabled={disabled}
        onClick={onRemove}
        className="grid size-4 place-items-center rounded text-muted outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
      >
        <Icon name="x" className="size-3" />
      </button>
    </span>
  );
}

function DomainListEditor({ label, hint, emptyText, values, saving, disabled, onChange }: {
  label: string;
  hint: string;
  emptyText: string;
  values: string[];
  saving: boolean;
  disabled: boolean;
  onChange: (next: string[]) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState("");
  const [invalid, setInvalid] = useState("");

  async function add(event: FormEvent) {
    event.preventDefault();
    const result = validateDomainPattern(draft);
    if (!result.ok) {
      setInvalid(result.error);
      return;
    }
    if (values.includes(result.value)) {
      setInvalid(`${result.value} is already in the list.`);
      return;
    }
    setInvalid("");
    // Cleared only after the server confirms; a failed save keeps the text.
    if (await onChange([...values, result.value])) setDraft("");
  }

  return (
    <div className="border-b border-border py-3 last:border-b-0">
      <p className="text-sm text-foreground">{label}</p>
      <p className="mt-0.5 text-sm text-muted">{hint}</p>
      {values.length > 0 ? (
        <div className="mt-2 flex flex-wrap gap-1.5">
          {values.map((value) => (
            <Chip
              key={value}
              label={value}
              removeLabel={`Remove ${value} from ${label.toLowerCase()}`}
              disabled={disabled}
              onRemove={() => void onChange(values.filter((item) => item !== value))}
            />
          ))}
        </div>
      ) : (
        <p className="mt-2 text-sm text-muted">{emptyText}</p>
      )}
      <form onSubmit={(event) => void add(event)} className="mt-2 flex flex-wrap items-center gap-2">
        <TextInput
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          placeholder="github.com or *.github.com"
          aria-label={`Add to ${label.toLowerCase()}`}
          disabled={disabled}
          className="w-64 max-w-full font-mono"
        />
        <Button size="xs" variant="secondary" type="submit" disabled={disabled || !draft.trim()}>
          Add
        </Button>
        {saving && (
          <span role="status" className="text-sm text-muted">
            Saving…
          </span>
        )}
      </form>
      {invalid && (
        <p role="alert" className="mt-1.5 text-sm text-danger">
          {invalid}
        </p>
      )}
    </div>
  );
}

function PortListEditor({ values, saving, disabled, onChange }: {
  values: number[];
  saving: boolean;
  disabled: boolean;
  onChange: (next: number[]) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState("");
  const [invalid, setInvalid] = useState("");

  async function add(event: FormEvent) {
    event.preventDefault();
    const result = validateLocalPort(draft);
    if (!result.ok) {
      setInvalid(result.error);
      return;
    }
    if (values.includes(result.value)) {
      setInvalid(`Port ${result.value} is already in the list.`);
      return;
    }
    setInvalid("");
    if (await onChange([...values, result.value])) setDraft("");
  }

  return (
    <div className="border-b border-border py-3 last:border-b-0">
      <p className="text-sm text-foreground">Allowed local ports</p>
      <p className="mt-0.5 text-sm text-muted">
        Localhost ports sandboxed commands may connect to (e.g. a local database or dev server).
      </p>
      {values.length > 0 ? (
        <div className="mt-2 flex flex-wrap gap-1.5">
          {values.map((value) => (
            <Chip
              key={value}
              label={String(value)}
              removeLabel={`Remove local port ${value}`}
              disabled={disabled}
              onRemove={() => void onChange(values.filter((item) => item !== value))}
            />
          ))}
        </div>
      ) : (
        <p className="mt-2 text-sm text-muted">No local ports allowed.</p>
      )}
      <form onSubmit={(event) => void add(event)} className="mt-2 flex flex-wrap items-center gap-2">
        <TextInput
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          placeholder="5432"
          inputMode="numeric"
          aria-label="Add an allowed local port"
          disabled={disabled}
          className="w-32 font-mono"
        />
        <Button size="xs" variant="secondary" type="submit" disabled={disabled || !draft.trim()}>
          Add
        </Button>
        {saving && (
          <span role="status" className="text-sm text-muted">
            Saving…
          </span>
        )}
      </form>
      {invalid && (
        <p role="alert" className="mt-1.5 text-sm text-danger">
          {invalid}
        </p>
      )}
    </div>
  );
}
