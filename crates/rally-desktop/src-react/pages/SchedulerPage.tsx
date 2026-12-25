import { Link } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import { Badge, Button, Card, EmptyState, Page, Select, TextInput } from "../components/ui";
import {
  createSchedule, deleteSchedule, errorMessage, listProjects, listScheduler, listSessions,
  pauseSchedule, resumeSchedule, runScheduleNow, scheduleHistory, updateSchedule,
  type ProjectInfo, type SchedulerAutomation, type SchedulerHistoryEntry,
  type SchedulerInput, type SessionInfo,
} from "../lib/api";
import { useRemote } from "../lib/hooks";
import {
  actionLabel, CRON_PRESETS, formatInZone, relativeFuture, sortAutomations,
  instantFromWallClock, timeZones, triggerLabel, validateSchedulerInput, wallClockInZone,
} from "../lib/scheduler";

const EMPTY = { automations: [], directories: [] };

export default function SchedulerPage({ embedded = false }: { embedded?: boolean } = {}) {
  const { data, loading, error, reload } = useRemote(listScheduler, EMPTY, []);
  const { data: projects } = useRemote(listProjects, [], []);
  const { data: sessions } = useRemote(listSessions, [], []);
  const [filter, setFilter] = useState("all");
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [editing, setEditing] = useState<SchedulerAutomation | "new" | null>(null);
  const [historyFor, setHistoryFor] = useState<SchedulerAutomation | null>(null);
  const [confirm, setConfirm] = useState<{ kind: "run" | "delete"; row: SchedulerAutomation } | null>(null);
  const [saving, setSaving] = useState(false);

  const rows = useMemo(() => sortAutomations(data.automations).filter((row) =>
    (filter === "all" || row.status === filter) &&
    `${row.name} ${row.directory} ${triggerLabel(row.trigger)}`.toLowerCase().includes(search.toLowerCase()),
  ), [data, filter, search]);
  const disabledDirs = data.directories.filter((d) => !d.enabled);

  async function act(key: string, work: () => Promise<unknown>, done: string) {
    if (busy) return;
    setBusy(key); setNotice(null);
    try { await work(); setNotice(done); reload(); }
    catch (cause) { setNotice(errorMessage(cause)); }
    finally { setBusy(null); }
  }

  const actions = (<>
    <Button onClick={reload} disabled={loading}><Icon name="refresh" className="size-4" />Refresh</Button>
    <Button variant="primary" disabled={saving} title={saving ? "A schedule is still saving (approval may be pending)" : undefined} onClick={() => setEditing("new")}><Icon name="plus" className="size-4" />New schedule</Button>
  </>);

  const content = (
    <>
      {embedded && <div className="mb-4 flex flex-wrap justify-end gap-2">{actions}</div>}
      <div className="mx-auto max-w-4xl space-y-4">
        {disabledDirs.length > 0 && (
          <Card title="Scheduler is off in some projects">
            <p className="text-sm text-muted">
              Schedules below stay visible and manageable, but they will not run while that project
              opts out with <code className="font-mono text-foreground">features.automations: false</code>.
              Remove that opt-out, or set:
            </p>
            <pre className="mt-2 overflow-x-auto rounded-lg bg-inset p-3 font-mono text-xs text-foreground">{`{ "features": { "automations": true } }`}</pre>
            <ul className="mt-2 space-y-1 text-xs text-muted">
              {disabledDirs.map((d) => <li key={d.directory} className="truncate" title={d.directory}>{d.directory}{d.exists ? "" : " (folder missing)"}</li>)}
            </ul>
          </Card>
        )}
        {notice && <p role="status" className="rounded-lg border border-border bg-surface px-3 py-2 text-sm text-foreground">{notice}</p>}
        <div className="flex flex-wrap items-center gap-2">
          <TextInput value={search} onChange={(e) => setSearch(e.target.value)} placeholder="Search schedules…" className="min-w-52 flex-1" aria-label="Search schedules" />
          <Select value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Filter by status">
            <option value="all">All statuses</option><option value="active">Active</option>
            <option value="paused">Paused</option><option value="done">Done</option>
          </Select>
        </div>

        {error && data.automations.length === 0 ? (
          <Card><EmptyState icon="alertTriangle" title="Couldn’t load schedules" description={`${error} Your schedules are not gone — this is a loading failure.`}
            action={<Button onClick={reload}>Retry</Button>} /></Card>
        ) : loading && data.automations.length === 0 ? (
          <p className="py-10 text-center text-sm text-muted">Loading schedules…</p>
        ) : rows.length === 0 ? (
          <Card><EmptyState icon="calendar" title={data.automations.length ? "No matching schedules" : "No schedules yet"}
            description="Create a one-off, interval or cron schedule. Shell and code actions ask for approval in their owner session before they can run unattended."
            action={<Button variant="primary" onClick={() => setEditing("new")}><Icon name="plus" className="size-4" />New schedule</Button>} /></Card>
        ) : rows.map((row) => {
          const dir = data.directories.find((d) => d.directory === row.directory);
          return (
            <Card key={row.id}>
              <div className="flex flex-wrap items-start gap-3">
                <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent/15 text-accent"><Icon name="calendar" className="size-4" /></div>
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="truncate text-sm font-semibold text-foreground" title={row.name}>{row.name}</h2>
                    <Badge tone={row.status === "active" ? "accent" : "muted"}>{row.status}</Badge>
                    {dir && !dir.enabled && <Badge tone="muted">project off</Badge>}
                  </div>
                  <p className="mt-1 text-sm text-muted">
                    <span dir="ltr" className="bidi-isolate font-mono text-xs">{triggerLabel(row.trigger)}</span>
                    {" · "}{row.tz}{" · "}{actionLabel(row.action)}
                  </p>
                  <p className="mt-1 truncate text-xs text-muted" title={row.directory}>{row.directory}</p>
                  <div className="mt-3 grid gap-2 text-xs text-muted sm:grid-cols-3">
                    <span><Icon name="clock" className="me-1 inline size-3.5" />Next: <span className="text-foreground">{row.status === "active" ? `${formatInZone(row.nextDueAt, row.tz)} ${relativeFuture(row.nextDueAt)}` : "—"}</span></span>
                    <span>Last: <span className="text-foreground">{row.lastRunAt ? formatInZone(row.lastRunAt, row.tz) : "never"}</span>{row.lastOutcome ? ` (${row.lastOutcome})` : ""}</span>
                    <span>Runs: <span className="text-foreground">{row.runCount}</span>{row.expires ? ` · expires ${formatInZone(row.expires, row.tz)}` : ""}</span>
                  </div>
                  {row.lastOutput && <p className="mt-2 line-clamp-2 whitespace-pre-wrap rounded-lg bg-inset p-2 font-mono text-xs text-muted">{row.lastOutput}</p>}
                  {row.sessionID && <Link to="/thread/$id" params={{ id: row.sessionID }} className="mt-2 inline-block text-xs text-accent hover:underline">Owner session</Link>}
                </div>
              </div>
              <div className="mt-4 flex flex-wrap gap-2 border-t border-border pt-3">
                <Button size="xs" disabled={busy !== null || row.status === "done" || row.trigger.type === "event" || (dir !== undefined && !dir.enabled)}
                  title={row.trigger.type === "event" ? "Event schedules run on their MCP event" : "Run once now without changing the schedule"}
                  onClick={() => setConfirm({ kind: "run", row })}>Run now</Button>
                {row.status === "active"
                  ? <Button size="xs" disabled={busy !== null} onClick={() => void act(`pause:${row.id}`, () => pauseSchedule(row.id), `Paused “${row.name}”.`)}>Pause</Button>
                  : row.status === "paused"
                    ? <Button size="xs" disabled={busy !== null || (dir !== undefined && !dir.enabled)} title={dir && !dir.enabled ? "Remove the features.automations opt-out in this project first" : undefined} onClick={() => void act(`resume:${row.id}`, () => resumeSchedule(row.id), `Resumed “${row.name}”.`)}>Resume</Button>
                    : null}
                <Button size="xs" disabled={busy !== null || saving || row.trigger.type === "event" || (dir !== undefined && !dir.enabled)}
                  title={row.trigger.type === "event" ? "Event schedules are edited by recreating them from a session" : dir && !dir.enabled ? "Remove the features.automations opt-out in this project first" : undefined}
                  onClick={() => setEditing(row)}><Icon name="edit" className="size-3.5" />Edit</Button>
                <Button size="xs" disabled={busy !== null} onClick={() => setHistoryFor(row)}>History</Button>
                <Button size="xs" disabled={busy !== null} className="ms-auto text-danger" onClick={() => setConfirm({ kind: "delete", row })}>
                  <Icon name="trash" className="size-3.5" />Delete</Button>
              </div>
              {confirm?.row.id === row.id && (
                <div className="mt-3 rounded-lg border border-border bg-canvas p-3" role="alertdialog" aria-label={`Confirm ${confirm.kind}`}>
                  <p className="text-sm text-foreground">
                    {confirm.kind === "run"
                      ? `Run “${row.name}” now? It runs once immediately; the schedule itself does not move.`
                      : `Delete “${row.name}” for good, including its run history?`}
                  </p>
                  <div className="mt-2 flex gap-2">
                    <Button size="xs" variant="primary" disabled={busy !== null} onClick={() => {
                      const kind = confirm.kind; setConfirm(null);
                      void act(`${kind}:${row.id}`,
                        () => kind === "run" ? runScheduleNow(row.id) : deleteSchedule(row.id),
                        kind === "run" ? `Started “${row.name}” — check History for the result.` : `Deleted “${row.name}”.`);
                    }}>{confirm.kind === "run" ? "Run now" : "Delete"}</Button>
                    <Button size="xs" variant="ghost" onClick={() => setConfirm(null)}>Cancel</Button>
                  </div>
                </div>
              )}
            </Card>
          );
        })}
      </div>

      {editing && (
        <ScheduleDialog
          row={editing === "new" ? null : editing}
          projects={projects} sessions={sessions}
          onClose={() => setEditing(null)}
          onSavingChange={setSaving}
          onSaved={(name) => { setEditing(null); setNotice(`Saved “${name}”.`); reload(); }}
          onSaveError={(message) => { setNotice(`Save failed: ${message}`); reload(); }}
        />
      )}
      {historyFor && <HistoryDialog row={historyFor} onClose={() => setHistoryFor(null)} />}
    </>
  );

  if (embedded) return content;
  return (
    <Page
      eyebrow="Automation"
      title="Scheduler"
      description="Scheduled prompts, shell commands and Code Mode programs. Times use each schedule’s own time zone."
      actions={actions}
    >
      {content}
    </Page>
  );
}

function Field({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return <label className="block"><span className="mb-1.5 block text-sm font-medium text-foreground">{label}</span>{children}
    {hint && <span className="mt-1.5 block text-xs text-muted">{hint}</span>}</label>;
}

const textareaClass = "w-full resize-none rounded-lg border border-border bg-canvas px-2.5 py-2 text-sm text-foreground outline-none placeholder:text-muted focus:border-accent focus-visible:ring-1 focus-visible:ring-accent";

function ScheduleDialog({ row, projects, sessions, onClose, onSaved, onSaveError, onSavingChange }: {
  row: SchedulerAutomation | null; projects: ProjectInfo[]; sessions: SessionInfo[];
  onClose: () => void; onSaved: (name: string) => void;
  onSaveError: (message: string) => void; onSavingChange: (saving: boolean) => void;
}) {
  const trigger = row?.trigger;
  const action = row?.action;
  const [name, setName] = useState(row?.name ?? "");
  const [directory, setDirectory] = useState(row?.directory ?? projects[0]?.canonical ?? projects[0]?.worktree ?? "");
  const [sessionID, setSessionID] = useState(row?.sessionID ?? "");
  const [triggerType, setTriggerType] = useState<"at" | "every" | "cron">(trigger?.type === "at" || trigger?.type === "every" ? trigger.type : "cron");
  const [at, setAt] = useState(trigger?.type === "at" ? wallClockInZone(Date.parse(trigger.at), row?.tz ?? "UTC") : "");
  const [everyAmount, setEveryAmount] = useState(trigger?.type === "every" ? trigger.every.split(/\s+/)[0] : "1");
  const [everyUnit, setEveryUnit] = useState(trigger?.type === "every" ? trigger.every.split(/\s+/)[1]?.replace(/s$/, "") ?? "hour" : "hour");
  const [cron, setCron] = useState(trigger?.type === "cron" ? trigger.cron : "0 8 * * 1-5");
  const [tz, setTz] = useState(row?.tz ?? Intl.DateTimeFormat().resolvedOptions().timeZone);
  const [expires, setExpires] = useState(wallClockInZone(row?.expires, row?.tz ?? "UTC"));
  const [actionType, setActionType] = useState<"prompt" | "shell" | "code">(action?.type ?? "prompt");
  const [prompt, setPrompt] = useState(action?.type === "prompt" ? action.prompt : "");
  const [targetKind, setTargetKind] = useState(action?.type === "prompt" && action.to?.subagent ? "subagent" : "session");
  const [targetSession, setTargetSession] = useState(action?.type === "prompt" ? action.to?.session ?? "" : "");
  const [subagent, setSubagent] = useState(action?.type === "prompt" ? action.to?.subagent ?? "" : "");
  const [command, setCommand] = useState(action?.type === "shell" ? action.command : "");
  const [code, setCode] = useState(action?.type === "code" ? action.code : "");
  const [codeArgs] = useState(action?.type === "code" ? action.args : undefined);
  const [busy, setBusy] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const projectSessions = sessions.filter((s) => !directory || s.location?.directory === directory);
  useEffect(() => {
    if (!row && !directory && projects.length > 0) setDirectory(projects[0].canonical ?? projects[0].worktree ?? "");
  }, [row, directory, projects]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  async function submit() {
    if (busy) return;
    const atMs = triggerType === "at" ? instantFromWallClock(at, tz) : 0;
    const expiresMs = expires ? instantFromWallClock(expires, tz) : 0;
    if ((triggerType === "at" && !Number.isFinite(atMs)) || (expires && !Number.isFinite(expiresMs))) {
      setFormError("That date/time does not exist in the chosen time zone (or is empty).");
      return;
    }
    const input: SchedulerInput = {
      name: name.trim(),
      sessionID: sessionID || undefined,
      directory: directory || undefined,
      trigger: triggerType === "at" ? { type: "at", at: new Date(atMs).toISOString(), tz }
        : triggerType === "every" ? { type: "every", every: `${everyAmount} ${everyUnit}${everyAmount === "1" ? "" : "s"}`, tz }
        : { type: "cron", cron: cron.trim(), tz },
      action: actionType === "prompt"
        ? { type: "prompt", prompt, to: targetKind === "subagent" ? { subagent: subagent.trim() } : { session: targetSession || sessionID } }
        : actionType === "shell" ? { type: "shell", command } : { type: "code", code, ...(codeArgs !== undefined ? { args: codeArgs } : {}) },
      expires: expires ? new Date(expiresMs).toISOString() : undefined,
    };
    const problem = validateSchedulerInput(input);
    if (problem) { setFormError(problem); return; }
    setBusy(true); onSavingChange(true); setFormError(null);
    try {
      if (row) await updateSchedule(row.id, input); else await createSchedule(input);
      onSaved(input.name);
    } catch (cause) { setFormError(errorMessage(cause)); onSaveError(errorMessage(cause)); }
    finally { setBusy(false); onSavingChange(false); }
  }

  return (
    <div className="fixed inset-0 z-50">
      <div aria-hidden className="absolute inset-0 bg-black/60 backdrop-blur-sm" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }} />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div role="dialog" aria-modal="true" aria-label={row ? "Edit schedule" : "New schedule"}
          className="pointer-events-auto flex max-h-[88vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl">
          <header className="flex items-start gap-3 border-b border-border px-5 py-4">
            <div className="grid size-8 place-items-center rounded-lg border border-border bg-surface text-accent"><Icon name="calendar" className="size-4" /></div>
            <div className="min-w-0 flex-1">
              <h2 className="text-base font-semibold text-foreground">{row ? "Edit schedule" : "New schedule"}</h2>
              <p className="text-sm text-muted">Shell/code approval asks appear in the owner session — saving may wait for your answer there.</p>
            </div>
            <Button size="icon" variant="ghost" aria-label="Close" onClick={onClose}><Icon name="x" className="size-4" /></Button>
          </header>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
            <Field label="Name"><TextInput className="w-full" autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Morning checks" /></Field>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field label="Project folder">
                <Select className="w-full" value={directory} onChange={(e) => setDirectory(e.target.value)} disabled={!!row}>
                  <option value="">Choose a project…</option>
                  {projects.map((p) => { const dir = p.canonical ?? p.worktree ?? ""; return <option key={p.id} value={dir}>{p.name ?? dir}</option>; })}
                  {row && !projects.some((p) => (p.canonical ?? p.worktree) === row.directory) && <option value={row.directory}>{row.directory}</option>}
                </Select>
              </Field>
              <Field label="Owner session" hint="Approves shell/code and parents subagent runs.">
                <Select className="w-full" value={sessionID} onChange={(e) => setSessionID(e.target.value)} disabled={!!row}>
                  <option value="">No owner session</option>
                  {projectSessions.map((s) => <option key={s.id} value={s.id}>{s.title?.trim() || s.id}</option>)}
                  {row?.sessionID && !sessions.some((s) => s.id === row.sessionID) && <option value={row.sessionID}>{row.sessionID}</option>}
                </Select>
              </Field>
            </div>
            <div className="grid gap-4 sm:grid-cols-3">
              <Field label="When">
                <Select className="w-full" value={triggerType} onChange={(e) => setTriggerType(e.target.value as typeof triggerType)}>
                  <option value="cron">Cron</option><option value="every">Interval</option><option value="at">Once</option>
                </Select>
              </Field>
              <Field label="Time zone">
                <Select className="w-full" value={tz} onChange={(e) => setTz(e.target.value)}>
                  {timeZones().map((zone) => <option key={zone} value={zone}>{zone}</option>)}
                </Select>
              </Field>
              <Field label="Expires (optional)" hint={`Wall-clock in ${tz}.`}><TextInput className="w-full" type="datetime-local" value={expires} onChange={(e) => setExpires(e.target.value)} /></Field>
            </div>
            {triggerType === "at" && <Field label="Run at" hint={`Wall-clock time in ${tz}.`}><TextInput className="w-full" type="datetime-local" value={at} onChange={(e) => setAt(e.target.value)} /></Field>}
            {triggerType === "every" && (
              <div className="grid gap-4 sm:grid-cols-2">
                <Field label="Every"><TextInput className="w-full" type="number" min="1" value={everyAmount} onChange={(e) => setEveryAmount(e.target.value)} /></Field>
                <Field label="Unit"><Select className="w-full" value={everyUnit} onChange={(e) => setEveryUnit(e.target.value)}>
                  <option value="second">seconds</option><option value="minute">minutes</option><option value="hour">hours</option><option value="day">days</option><option value="week">weeks</option>
                </Select></Field>
              </div>
            )}
            {triggerType === "cron" && (
              <Field label="Cron expression" hint="minute hour day month weekday, in the chosen time zone.">
                <div className="flex flex-wrap gap-2">
                  {CRON_PRESETS.map((preset) => <Button key={preset.cron} size="xs" onClick={() => setCron(preset.cron)}>{preset.label}</Button>)}
                </div>
                <TextInput className="mt-2 w-full font-mono" dir="ltr" value={cron} onChange={(e) => setCron(e.target.value)} placeholder="0 8 * * 1-5" />
              </Field>
            )}
            <Field label="Action">
              <Select className="w-full" value={actionType} onChange={(e) => setActionType(e.target.value as typeof actionType)}>
                <option value="prompt">Send a prompt</option><option value="shell">Run a shell command</option><option value="code">Run Code Mode</option>
              </Select>
            </Field>
            {actionType === "prompt" && <>
              <Field label="Prompt"><textarea className={textareaClass} rows={4} value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder="Check the build and report failures." /></Field>
              <div className="grid gap-4 sm:grid-cols-2">
                <Field label="Target"><Select className="w-full" value={targetKind} onChange={(e) => setTargetKind(e.target.value)}>
                  <option value="session">Existing session</option><option value="subagent">New subagent each run</option></Select></Field>
                {targetKind === "session"
                  ? <Field label="Target session"><Select className="w-full" value={targetSession} onChange={(e) => setTargetSession(e.target.value)}>
                      <option value="">Owner session</option>
                      {projectSessions.map((s) => <option key={s.id} value={s.id}>{s.title?.trim() || s.id}</option>)}
                      {targetSession && !projectSessions.some((s) => s.id === targetSession) && <option value={targetSession}>{targetSession}</option>}
                    </Select></Field>
                  : <Field label="Subagent"><TextInput className="w-full" value={subagent} onChange={(e) => setSubagent(e.target.value)} placeholder="general" /></Field>}
              </div>
            </>}
            {actionType === "shell" && <Field label="Shell command" hint="Fixed command, approved once here, then run unattended (30s cap, sandbox rules apply).">
              <textarea className={`${textareaClass} font-mono`} dir="ltr" rows={3} value={command} onChange={(e) => setCommand(e.target.value)} placeholder="cargo test" /></Field>}
            {actionType === "code" && <Field label="Code Mode program" hint="Runs without a model; tool approval is checked against the owner session.">
              <textarea className={`${textareaClass} font-mono`} dir="ltr" rows={6} value={code} onChange={(e) => setCode(e.target.value)} placeholder="return { send: { prompt: '…' } }" /></Field>}
            {busy && (actionType === "shell" || actionType === "code") && (
              <p role="status" className="text-sm text-muted">
                Waiting for approval in the owner session — open it to answer. You can close this
                dialog; saving continues and the schedule appears in the list.
                {sessionID && <> <Link to="/thread/$id" params={{ id: sessionID }} className="text-accent hover:underline">Open owner session</Link></>}
              </p>
            )}
            {formError && <p role="alert" className="text-sm text-danger">{formError}</p>}
          </div>
          <footer className="flex justify-end gap-2 border-t border-border px-5 py-3">
            <Button variant="ghost" onClick={onClose}>{busy ? "Close (saving continues)" : "Cancel"}</Button>
            <Button variant="primary" onClick={() => void submit()} disabled={busy}>{busy ? "Saving…" : row ? "Save schedule" : "Create schedule"}</Button>
          </footer>
        </div>
      </div>
    </div>
  );
}

function HistoryDialog({ row, onClose }: { row: SchedulerAutomation; onClose: () => void }) {
  const { data: history, loading, error } = useRemote(() => scheduleHistory(row.id), [] as SchedulerHistoryEntry[], [row.id]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-50">
      <div aria-hidden className="absolute inset-0 bg-black/60 backdrop-blur-sm" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }} />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div role="dialog" aria-modal="true" aria-label={`History of ${row.name}`}
          className="pointer-events-auto flex max-h-[85vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl">
          <header className="flex items-center gap-3 border-b border-border px-5 py-4">
            <div className="min-w-0 flex-1"><h2 className="truncate text-base font-semibold text-foreground">{row.name} — history</h2>
              <p className="text-sm text-muted">Newest first, up to 100 recorded runs.</p></div>
            <Button size="icon" variant="ghost" aria-label="Close history" onClick={onClose}><Icon name="x" className="size-4" /></Button>
          </header>
          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            {loading ? <p className="text-sm text-muted">Loading history…</p>
              : error ? <p role="alert" className="text-sm text-danger">{error}</p>
              : history.length === 0 ? <EmptyState icon="clock" title="No runs yet" description="Runs will appear here with their outcome and output." />
              : <div className="divide-y divide-border">{history.map((entry) => (
                  <div key={`${entry.id}-${entry.startedAt}`} className="py-3">
                    <div className="flex flex-wrap items-center gap-2 text-sm">
                      <Badge tone={entry.outcome === "failed" ? "muted" : "accent"}>{entry.outcome}</Badge>
                      <span className="text-foreground">Run {entry.run}</span>
                      <span className="text-muted">{entry.source} · {formatInZone(entry.startedAt, row.tz)}{entry.synthesized ? " · last run before history recording" : ""}</span>
                    </div>
                    {entry.output && <pre className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap rounded-lg bg-inset p-2 font-mono text-xs text-muted">{entry.output}</pre>}
                  </div>))}</div>}
          </div>
        </div>
      </div>
    </div>
  );
}
