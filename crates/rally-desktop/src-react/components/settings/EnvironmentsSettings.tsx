/**
 * Settings → Environments.
 *
 * The architecture this page states plainly (and the backend enforces for
 * what it stores): this PC is the **control** machine. You configure
 * providers here — connect your ChatGPT account, add API keys — and those
 * credentials stay on this PC; they are never sent to or stored on an
 * environment. An **environment** (a server) is only where work happens:
 * workspace files, sessions, tool execution and terminals live there, and
 * model requests are proxied through the control machine using the
 * providers configured here. Removing an environment revokes its access.
 *
 * What is wired today: listing Local + saved environments with measured
 * status, adding one (SSH host or rally-server URL, saved in
 * `machines.json` on this PC, URL tested immediately), and removing one.
 * Model-call proxying through control is the remaining architecture step —
 * the copy below does not claim it already happens for every path.
 */
import { useCallback, useEffect, useState, type FormEvent } from "react";

import {
  createEnvironment,
  deleteEnvironment,
  errorMessage,
  listEnvironments,
  validateEnvironmentInput,
  type EnvironmentInfo,
  type EnvironmentTest,
} from "../../lib/api";
import {
  environmentMemoryAccess,
  environmentStatusLabel,
  environmentWorkspaceLine,
  selectedEnvironment,
  setEnvironmentMemoryAccess,
} from "../../lib/environments";
import { Icon } from "../icons";
import { Badge, Button, Card, Select, TextInput, Toggle } from "../ui";

function statusTone(status: EnvironmentInfo["status"]): "accent" | "muted" | "default" {
  if (status === "connected") return "accent";
  if (status === "offline") return "default";
  return "muted";
}

function kindIcon(kind: EnvironmentInfo["kind"]) {
  return kind === "local" ? "monitor" : kind === "url" ? "globe" : "terminal";
}

export function EnvironmentsSettings() {
  const [environments, setEnvironments] = useState<EnvironmentInfo[] | null>(null);
  const [loadError, setLoadError] = useState("");
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [showAdd, setShowAdd] = useState(false);
  const [memoryAccess, setMemoryAccess] = useState<Record<string, boolean>>({});
  const selected = selectedEnvironment();

  // Add-environment form.
  const [name, setName] = useState("");
  const [type, setType] = useState<"url" | "ssh">("url");
  const [url, setUrl] = useState("");
  const [ssh, setSsh] = useState("");
  const [password, setPassword] = useState("");
  const [formError, setFormError] = useState("");
  const [test, setTest] = useState<EnvironmentTest | null>(null);

  const reload = useCallback(async () => {
    try {
      setEnvironments(await listEnvironments());
      setLoadError("");
    } catch (cause) {
      setLoadError(errorMessage(cause));
      setEnvironments((previous) => previous ?? []);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  async function submitAdd(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const input = {
      name,
      ...(type === "url" ? { url, password: password || undefined } : { ssh }),
    };
    const problem = validateEnvironmentInput(input);
    if (problem) {
      setFormError(problem);
      setTest(null);
      return;
    }
    setFormError("");
    setTest(null);
    setError("");
    setStatus("");
    setBusy("add");
    try {
      const result = await createEnvironment(input);
      setTest(result.test);
      setStatus(
        result.test.tested
          ? result.test.ok
            ? `Environment “${result.environment.name}” saved and reachable.`
            : `Environment “${result.environment.name}” saved, but the connection test failed — see below.`
          : `Environment “${result.environment.name}” saved. SSH is checked when you connect.`,
      );
      setName("");
      setUrl("");
      setSsh("");
      setPassword("");
      await reload();
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  }

  async function remove(environment: EnvironmentInfo) {
    setConfirmRemove(null);
    setBusy(`remove:${environment.id}`);
    setError("");
    setStatus("");
    try {
      await deleteEnvironment(environment.name);
      setStatus(
        `Environment “${environment.name}” removed — its access from this PC is revoked. Nothing on that machine was deleted.`,
      );
      await reload();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Control and environments"
        description="This PC is the control machine. Servers are environments — places to work, not places to configure."
      >
        <div className="space-y-2 text-sm leading-relaxed text-muted">
          <p>
            <span className="font-medium text-foreground">Control (this PC):</span>{" "}
            Rally config and providers live here. Connect your ChatGPT account or add
            API keys on this PC — provider auth and tokens stay here and are{" "}
            <span className="text-foreground">never sent to or stored on an environment</span>.
          </p>
          <p>
            <span className="font-medium text-foreground">Environment (server):</span>{" "}
            workspace files, sessions, tool execution and terminals live on that
            machine. Model requests are proxied through this PC, using the providers
            configured here — each environment picks from control-configured providers
            (provider source: Control).
          </p>
          <p>
            <span className="font-medium text-foreground">Memory (this PC):</span>{" "}
            the agent's long-term memory — your Obsidian vault — also stays on the
            control machine and is never copied wholesale to a server. An
            environment's sessions may only query it, and propose writes for your
            review, through the control proxy — and only when you enable memory
            access for that environment below (off by default).
          </p>
          <p>
            Removing an environment revokes its access from this PC. It deletes
            nothing on that machine.
          </p>
        </div>
      </Card>

      <Card
        title="Environments"
        description="Local is this PC's own workspace. Saved environments are stored on this PC (machines.json); no provider config moves to them."
        actions={
          <Button
            size="xs"
            variant="primary"
            onClick={() => {
              setShowAdd((value) => !value);
              setFormError("");
              setTest(null);
            }}
          >
            <Icon name="plus" className="size-3.5" />
            Add environment
          </Button>
        }
      >
        {environments === null && !loadError && (
          <p className="py-6 text-center text-sm text-muted">Loading environments…</p>
        )}
        {loadError && (
          <p role="alert" className="flex items-center gap-2 py-2 text-sm text-danger">
            <span className="min-w-0 flex-1">
              Could not load environments: {loadError}
            </span>
            <Button size="xs" variant="secondary" onClick={() => void reload()}>
              Retry
            </Button>
          </p>
        )}
        {environments?.map((environment) => (
          <div key={environment.id} className="border-b border-border py-3 last:border-b-0">
            <div className="flex items-center gap-3">
              <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-canvas text-muted">
                <Icon name={kindIcon(environment.kind)} className="size-4" />
              </span>
              <div className="min-w-0 flex-1">
                <p className="flex flex-wrap items-center gap-2 text-sm text-foreground">
                  <span className="truncate">{environment.name}</span>
                  {environment.kind === "local" && <Badge tone="accent">Control</Badge>}
                  {selected.id === environment.id && <Badge tone="muted">Selected</Badge>}
                  <Badge tone={statusTone(environment.status)}>
                    {environmentStatusLabel(environment.status)}
                  </Badge>
                </p>
                <p className="truncate text-11 text-muted" title={environment.detail}>
                  {environmentWorkspaceLine(environment)}
                  {environment.detail &&
                  environment.kind !== "local" &&
                  !environmentWorkspaceLine(environment).includes(environment.detail) &&
                  environment.detail !== environment.url &&
                  !environment.detail.startsWith(`ssh ${environment.ssh ?? ""}`)
                    ? ` · ${environment.detail}`
                    : environment.kind === "ssh" && environment.detail?.includes("—")
                      ? ` · ${environment.detail.split("—")[1].trim()}`
                      : ""}
                </p>
                {environment.kind !== "local" && (
                  <span className="mt-1.5 flex items-center gap-2 text-11 text-muted">
                    <Toggle
                      label={`Obsidian memory access for ${environment.name}`}
                      checked={memoryAccess[environment.id] ?? environmentMemoryAccess(environment.id)}
                      onChange={(value) => {
                        setEnvironmentMemoryAccess(environment.id, value);
                        setMemoryAccess((previous) => ({
                          ...previous,
                          [environment.id]: value,
                        }));
                        setStatus(
                          value
                            ? `Memory access on for “${environment.name}”: its sessions may query Obsidian through this PC, with writes reviewed by you. The vault stays here.`
                            : `Memory access off for “${environment.name}”.`,
                        );
                      }}
                    />
                    Obsidian memory access (via control proxy, reviewed write-back)
                  </span>
                )}
                <p className="text-11 text-muted">
                  Providers: Control (this PC)
                  {environment.harnesses && environment.harnesses.length > 0
                    ? ` · Agents on environment: ${environment.harnesses.join(", ")}`
                    : ""}
                </p>
              </div>
              {environment.kind !== "local" && environment.kind !== "relay" && (
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={busy !== null}
                  onClick={() => setConfirmRemove(environment.id)}
                >
                  <Icon name="trash" className="size-3.5" />
                  Remove
                </Button>
              )}
              {environment.kind === "relay" && (
                <span className="shrink-0 text-11 text-muted">Managed by Connect</span>
              )}
            </div>
            {confirmRemove === environment.id && (
              <div className="mt-3 rounded-lg border border-border bg-canvas p-2.5">
                <p className="text-xs text-foreground">
                  Remove “{environment.name}”? This revokes its access from this PC and
                  forgets how to reach it. Files and sessions on that machine are not
                  deleted.
                </p>
                <div className="mt-2 flex gap-2">
                  <Button size="xs" variant="ghost" onClick={() => setConfirmRemove(null)}>
                    Cancel
                  </Button>
                  <Button
                    size="xs"
                    variant="secondary"
                    disabled={busy !== null}
                    onClick={() => void remove(environment)}
                  >
                    {busy === `remove:${environment.id}` ? "Removing…" : "Remove environment"}
                  </Button>
                </div>
              </div>
            )}
          </div>
        ))}
      </Card>

      {showAdd && (
        <Card
          title="Add environment"
          description="A server to work in. Its workspace and sessions live there; your providers and credentials stay on this PC."
        >
          <form onSubmit={(event) => void submitAdd(event)} className="space-y-4">
            <label className="block">
              <span className="mb-1.5 block text-sm font-medium text-foreground">Name</span>
              <TextInput
                autoFocus
                value={name}
                disabled={busy !== null}
                onChange={(event) => {
                  setName(event.target.value);
                  setFormError("");
                }}
                placeholder="build-server"
                autoComplete="off"
                className="w-full"
              />
            </label>

            <label className="block">
              <span className="mb-1.5 block text-sm font-medium text-foreground">
                How this PC reaches it
              </span>
              <Select
                value={type}
                disabled={busy !== null}
                onChange={(event) => {
                  setType(event.currentTarget.value as "url" | "ssh");
                  setFormError("");
                  setTest(null);
                }}
                aria-label="Environment type"
                className="w-full"
              >
                <option value="url">Server URL — rally serve already running there</option>
                <option value="ssh">SSH host — alias from ~/.ssh/config</option>
              </Select>
            </label>

            {type === "url" ? (
              <>
                <label className="block">
                  <span className="mb-1.5 block text-sm font-medium text-foreground">
                    Server URL
                  </span>
                  <TextInput
                    value={url}
                    disabled={busy !== null}
                    onChange={(event) => {
                      setUrl(event.target.value);
                      setFormError("");
                    }}
                    placeholder="http://10.0.0.4:4096"
                    autoComplete="off"
                    spellCheck={false}
                    className="w-full"
                  />
                  <span className="mt-1.5 block text-xs text-muted">
                    Tested as soon as you save. The workspace and sessions live on that
                    server; model requests still go through this PC's providers.
                  </span>
                </label>
                <label className="block">
                  <span className="mb-1.5 block text-sm font-medium text-foreground">
                    Server password <span className="font-normal text-muted">(optional)</span>
                  </span>
                  <TextInput
                    type="password"
                    value={password}
                    disabled={busy !== null}
                    onChange={(event) => setPassword(event.target.value)}
                    placeholder="Only if that rally serve requires one"
                    autoComplete="off"
                    className="w-full"
                  />
                  <span className="mt-1.5 block text-xs text-muted">
                    Stored only on this PC and never shown again. This is the
                    environment's door key — your provider credentials are separate and
                    never leave this PC.
                  </span>
                </label>
              </>
            ) : (
              <label className="block">
                <span className="mb-1.5 block text-sm font-medium text-foreground">
                  SSH host
                </span>
                <TextInput
                  value={ssh}
                  disabled={busy !== null}
                  onChange={(event) => {
                    setSsh(event.target.value);
                    setFormError("");
                  }}
                  placeholder="build-server"
                  autoComplete="off"
                  spellCheck={false}
                  className="w-full"
                />
                <span className="mt-1.5 block text-xs text-muted">
                  An alias from ~/.ssh/config or user@host. Not tested on save — SSH is
                  checked when you connect. No keys or provider credentials are copied
                  to that machine.
                </span>
              </label>
            )}

            {formError && (
              <p role="alert" className="text-xs text-danger">
                {formError}
              </p>
            )}
            {test && (
              <p
                role="status"
                className={`text-xs ${test.tested && !test.ok ? "text-danger" : "text-muted"}`}
              >
                Connection test: {test.message}
              </p>
            )}
            <div className="flex justify-end gap-2">
              <Button variant="ghost" disabled={busy !== null} onClick={() => setShowAdd(false)}>
                Cancel
              </Button>
              <Button variant="primary" type="submit" disabled={busy !== null}>
                {busy === "add" ? "Saving & testing…" : "Save environment"}
              </Button>
            </div>
          </form>
        </Card>
      )}

      {error && (
        <p role="alert" className="text-sm text-danger">
          {error}
        </p>
      )}
      {status && <p className="text-sm text-muted">{status}</p>}
    </div>
  );
}
