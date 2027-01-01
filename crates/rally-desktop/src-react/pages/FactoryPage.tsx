import { useId, useMemo, useState } from "react";

import { Icon, type IconName } from "../components/icons";
import { Badge, Button, EmptyState, Page, Select, TextInput } from "../components/ui";
import {
  morningReport,
  type DispatchPlan,
  type Dispatcher,
} from "../lib/factory";
import {
  FACTORY_COLUMNS,
  FACTORY_OFFBOARD_STATES,
  FACTORY_STATE_LABELS,
  factoryBudgetLabels,
  factoryTicketProblems,
  factoryTicketsFromRecords,
  groupFactoryTickets,
  type FactoryColumn,
  type FactoryTicket,
  type FactoryTicketState,
} from "../lib/factoryBoard";
import { loadLocalFactory, saveLocalFactory } from "../lib/factoryLocal";

const COLUMN_ICONS: Record<FactoryTicketState, IconName> = {
  planned: "calendar",
  building: "wrench",
  proving: "flask",
  "needs-you": "bell",
  merged: "check",
  parked: "archive",
  killed: "stop",
};

interface CardActions {
  dispatch: (id: string) => void;
  submitEvidence: (
    id: string,
    evidence: {
      verifyExitCode: number;
      diffLines: number;
      changedFiles: string[];
      attempts: number;
      rounds: number;
    },
  ) => void;
  park: (id: string, note: string) => void;
  unpark: (id: string, note: string) => void;
  requestOwner: (id: string, note: string) => void;
  recordMerged: (id: string, note: string) => void;
}

/**
 * Software Factory board: Planned → Building → Proving → Needs you →
 * Merged, with Parked/Killed surfaced below. The feed is real and local:
 * a core Dispatcher persisted in this browser profile's storage
 * (lib/factoryLocal.ts). Tickets are created, dispatched, evidenced and
 * merged through the dispatcher's gates here; dispatch records the plan
 * and ledger locally and does not spawn agents from this page. Passing
 * `tickets` renders a read-only board from another feed instead.
 */
export default function FactoryPage({
  tickets,
}: {
  /** Read-only tickets from another feed; omit for the local factory. */
  tickets?: readonly FactoryTicket[];
} = {}) {
  const [loaded] = useState(loadLocalFactory);
  const dispatcher = loaded.dispatcher;
  const [version, setVersion] = useState(0);
  const [error, setError] = useState<string | null>(loaded.loadError ?? null);
  const [lastPlan, setLastPlan] = useState<DispatchPlan | null>(null);
  const [killArmed, setKillArmed] = useState(false);

  const local = tickets === undefined;
  const shown = useMemo(
    () =>
      local
        ? factoryTicketsFromRecords(dispatcher.recordsSnapshot())
        : [...tickets],
    // dispatcher is mutable; version bumps after each mutation.
    [local, tickets, dispatcher, version],
  );
  const grouped = useMemo(() => groupFactoryTickets(shown), [shown]);
  const needsYou = grouped["needs-you"].length;
  const parked = grouped.parked.length;
  const killed = grouped.killed.length;

  /** Run a dispatcher mutation, persist it, and surface refusals inline. */
  const mutate = (fn: (d: Dispatcher) => void) => {
    try {
      fn(dispatcher);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    if (!saveLocalFactory(dispatcher)) {
      setError(
        "Local factory storage refused the save (quota or privacy mode); " +
          "changes are in memory only for this session.",
      );
    }
    setVersion((v) => v + 1);
  };

  const actions: CardActions = {
    dispatch: (id) =>
      mutate((d) => {
        const result = d.dispatchPlanned(id);
        if (!result.ok) throw new Error(result.errors.join("; "));
        setLastPlan(result.plan);
      }),
    submitEvidence: (id, evidence) =>
      mutate((d) => {
        const result = d.submitEvidence(id, { ...evidence, elapsedMinutes: 0 });
        if (!result.pass) {
          throw new Error(
            `Gates failed, ticket parked: ${result.failures
              .map((f) => `${f.gate}: ${f.detail}`)
              .join("; ")}`,
          );
        }
      }),
    park: (id, note) => mutate((d) => void d.park(id, note)),
    unpark: (id, note) => mutate((d) => void d.unpark(id, note)),
    requestOwner: (id, note) => mutate((d) => void d.requestOwner(id, note)),
    recordMerged: (id, note) => mutate((d) => void d.recordMerged(id, note)),
  };

  const createTicket = (input: unknown, dispatchNow: boolean) =>
    mutate((d) => {
      const result = dispatchNow ? d.dispatch(input) : d.plan(input);
      if (!result.ok) throw new Error(result.errors.join("; "));
      setLastPlan(result.plan);
    });

  return (
    <Page
      eyebrow="Software factory"
      title="Factory"
      description="Tickets move Planned → Building → Proving → Needs you → Merged. Each ticket carries its outcome, verify command and budget; gates enforce them, merge stays on your word."
      actions={
        local ? (
          dispatcher.killSwitchEngaged ? (
            <Button
              size="xs"
              variant="primary"
              onClick={() => mutate((d) => d.releaseKillSwitch())}
            >
              Release kill switch
            </Button>
          ) : killArmed ? (
            <span className="flex items-center gap-1.5">
              <Button
                size="xs"
                variant="primary"
                onClick={() => {
                  setKillArmed(false);
                  mutate((d) => void d.engageKillSwitch("engaged from Factory page"));
                }}
              >
                Confirm kill switch
              </Button>
              <Button size="xs" variant="ghost" onClick={() => setKillArmed(false)}>
                Cancel
              </Button>
            </span>
          ) : (
            <Button size="xs" variant="outline" onClick={() => setKillArmed(true)}>
              <Icon name="stop" className="size-3.5" />
              Kill switch
            </Button>
          )
        ) : undefined
      }
    >
      {local && (
        <p
          role="status"
          className="mb-4 flex items-start gap-2 rounded-lg border border-border bg-surface px-3 py-2 text-sm text-muted"
        >
          <Icon name="info" className="mt-0.5 size-4 shrink-0 text-accent" />
          <span>
            <span className="font-medium text-foreground">Local factory.</span>{" "}
            Tickets, gates and the ledger live in this browser profile's storage
            only — not synced, not shared. Dispatching records the dispatch plan
            locally; it does not spawn agents from this page.
            {dispatcher.killSwitchEngaged && (
              <span className="font-medium text-danger">
                {" "}
                Kill switch engaged: dispatch, unpark and merge are blocked.
              </span>
            )}
          </span>
        </p>
      )}

      {error && (
        <p
          role="alert"
          className="mb-4 flex items-start gap-2 rounded-lg border border-danger/40 bg-surface px-3 py-2 text-sm text-danger"
        >
          <Icon name="alertTriangle" className="mt-0.5 size-4 shrink-0" />
          <span dir="auto">{error}</span>
        </p>
      )}

      {local && <CreateTicketForm dispatcher={dispatcher} onCreate={createTicket} />}

      {local && lastPlan && (
        <details className="mb-4 rounded-lg border border-border bg-surface px-3 py-2 text-sm">
          <summary className="cursor-pointer font-medium text-foreground">
            Dispatch plan for {lastPlan.ticketId} ({lastPlan.steps.length} steps)
          </summary>
          <ol className="mt-2 space-y-1 text-muted">
            {lastPlan.steps.map((step) => (
              <li key={step.id} dir="auto">
                <span className="font-mono text-xs text-foreground">{step.id}</span>{" "}
                {step.tool}
                {step.agent ? ` · agent ${step.agent}` : " · root Lead"}
                {step.dependsOn.length > 0
                  ? ` · after ${step.dependsOn.join(", ")}`
                  : ""}
                {step.requires ? ` · requires ${step.requires}` : ""}
              </li>
            ))}
          </ol>
        </details>
      )}

      <p className="mb-3 text-sm text-muted" role="status">
        {shown.length} ticket{shown.length === 1 ? "" : "s"}
        {needsYou > 0 ? ` · ${needsYou} needs you` : " · nothing needs you"}
        {` · ${parked} parked · ${killed} killed`}
        {local ? " · local" : ""}
      </p>

      {shown.length === 0 ? (
        <div className="rounded-xl border border-border/60 bg-surface/40">
          <EmptyState
            icon="layers"
            title="No factory tickets yet"
            description={
              local
                ? "Create the first ticket above: outcome, verify command and budget. It lands in Planned, then dispatch moves it to Building under the gates."
                : "Tickets will flow through Planned, Building, Proving, Needs you and Merged here — each with its outcome, verify command and budget."
            }
          />
        </div>
      ) : (
        <div className="grid items-start gap-3 sm:grid-cols-2 xl:grid-cols-5">
          {FACTORY_COLUMNS.map((column) => (
            <FactoryColumnView
              key={column.state}
              column={column}
              tickets={grouped[column.state]}
              actions={local ? actions : undefined}
            />
          ))}
        </div>
      )}

      <section aria-labelledby="factory-offboard" className="mt-4">
        <h2
          id="factory-offboard"
          className="flex items-center gap-1.5 text-sm font-semibold text-foreground"
        >
          <Icon name="archive" className="size-4 shrink-0 text-accent" />
          Parked / killed
          <Badge tone="muted">{parked} parked</Badge>
          <Badge tone="muted">{killed} killed</Badge>
        </h2>
        <p className="mt-1 text-xs leading-relaxed text-muted">
          Blocked and stopped work stays visible with its reason. Parked tickets
          can unpark; killed tickets never resurrect.
        </p>
        {parked + killed === 0 ? (
          <p className="mt-2 rounded-lg border border-dashed border-border px-3 py-4 text-center text-xs leading-relaxed text-muted">
            Nothing parked or killed.
          </p>
        ) : (
          <ul className="mt-2 grid items-start gap-3 sm:grid-cols-2 xl:grid-cols-3">
            {FACTORY_OFFBOARD_STATES.flatMap((state) =>
              grouped[state].map((ticket) => (
                <li key={ticket.id}>
                  <FactoryTicketCard
                    ticket={ticket}
                    columnLabel={FACTORY_STATE_LABELS[state]}
                    actions={local ? actions : undefined}
                  />
                </li>
              )),
            )}
          </ul>
        )}
      </section>

      {local && (
        <details className="mt-4 rounded-lg border border-border bg-surface px-3 py-2 text-sm">
          <summary className="cursor-pointer font-medium text-foreground">
            Morning report ({dispatcher.ledger.all().length} ledger entries)
          </summary>
          <pre
            dir="ltr"
            className="bidi-isolate mt-2 whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-muted"
          >
            {morningReport(
              dispatcher.ledger.all(),
              new Date().toISOString().slice(0, 10),
            )}
          </pre>
        </details>
      )}
    </Page>
  );
}

function CreateTicketForm({
  dispatcher,
  onCreate,
}: {
  dispatcher: Dispatcher;
  onCreate: (input: unknown, dispatchNow: boolean) => void;
}) {
  const uid = useId();
  const [title, setTitle] = useState("");
  const [outcome, setOutcome] = useState("");
  const [verify, setVerify] = useState("");
  const [constraints, setConstraints] = useState("");
  const [minutes, setMinutes] = useState("60");
  const [attempts, setAttempts] = useState("3");
  const [diffLines, setDiffLines] = useState("400");
  const [arena, setArena] = useState("1");

  const submit = (dispatchNow: boolean) => {
    const slug =
      title
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-+|-+$/g, "")
        .slice(0, 40) || "ticket";
    let id = `local-${slug}`;
    for (let n = 2; dispatcher.record(id); n++) id = `local-${slug}-${n}`;
    onCreate(
      {
        id,
        title,
        outcome,
        constraints: constraints
          .split(",")
          .map((c) => c.trim())
          .filter(Boolean),
        verify: { command: verify },
        budget: {
          maxMinutes: Number(minutes),
          maxAttempts: Number(attempts),
          maxDiffLines: Number(diffLines),
        },
        arena: Number(arena),
      },
      dispatchNow,
    );
  };

  const field = (
    label: string,
    id: string,
    control: React.ReactNode,
    className = "",
  ) => (
    <div className={className}>
      <label htmlFor={id} className="mb-1 block text-xs font-medium text-muted">
        {label}
      </label>
      {control}
    </div>
  );

  return (
    <section
      aria-labelledby={`${uid}-heading`}
      className="mb-4 rounded-xl border border-border/60 bg-surface/40 p-3"
    >
      <h2 id={`${uid}-heading`} className="text-sm font-semibold text-foreground">
        New local ticket
      </h2>
      <div className="mt-2 grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
        {field(
          "Title",
          `${uid}-title`,
          <TextInput
            id={`${uid}-title`}
            value={title}
            onChange={(e) => setTitle(e.currentTarget.value)}
            placeholder="Fix the thing"
            className="w-full"
          />,
        )}
        {field(
          "Outcome",
          `${uid}-outcome`,
          <TextInput
            id={`${uid}-outcome`}
            value={outcome}
            onChange={(e) => setOutcome(e.currentTarget.value)}
            placeholder="What done looks like"
            className="w-full"
          />,
        )}
        {field(
          "Verify command",
          `${uid}-verify`,
          <TextInput
            id={`${uid}-verify`}
            dir="ltr"
            value={verify}
            onChange={(e) => setVerify(e.currentTarget.value)}
            placeholder="npm test"
            className="w-full font-mono"
          />,
        )}
        {field(
          "Constraints (comma separated)",
          `${uid}-constraints`,
          <TextInput
            id={`${uid}-constraints`}
            value={constraints}
            onChange={(e) => setConstraints(e.currentTarget.value)}
            placeholder="No new deps"
            className="w-full"
          />,
        )}
        {field(
          "Budget minutes",
          `${uid}-minutes`,
          <TextInput
            id={`${uid}-minutes`}
            type="number"
            min="1"
            value={minutes}
            onChange={(e) => setMinutes(e.currentTarget.value)}
            className="w-full"
          />,
        )}
        {field(
          "Budget attempts",
          `${uid}-attempts`,
          <TextInput
            id={`${uid}-attempts`}
            type="number"
            min="1"
            value={attempts}
            onChange={(e) => setAttempts(e.currentTarget.value)}
            className="w-full"
          />,
        )}
        {field(
          "Budget diff lines",
          `${uid}-diff`,
          <TextInput
            id={`${uid}-diff`}
            type="number"
            min="1"
            value={diffLines}
            onChange={(e) => setDiffLines(e.currentTarget.value)}
            className="w-full"
          />,
        )}
        {field(
          "Blind builders",
          `${uid}-arena`,
          <Select
            id={`${uid}-arena`}
            aria-label="Blind builders"
            value={arena}
            onChange={(e) => setArena(e.currentTarget.value)}
            className="w-full"
          >
            <option value="1">1 builder</option>
            <option value="2">2 blind builders</option>
            <option value="3">3 blind builders</option>
          </Select>,
        )}
      </div>
      <div className="mt-3 flex flex-wrap gap-1.5">
        <Button size="xs" variant="primary" onClick={() => submit(true)}>
          Create &amp; dispatch
        </Button>
        <Button size="xs" onClick={() => submit(false)}>
          Create planned
        </Button>
      </div>
    </section>
  );
}

function FactoryColumnView({
  column,
  tickets,
  actions,
}: {
  column: FactoryColumn;
  tickets: FactoryTicket[];
  actions?: CardActions;
}) {
  const headingId = `factory-column-${column.state}`;
  return (
    <section
      aria-labelledby={headingId}
      className={`min-w-0 rounded-xl border bg-surface/40 p-2.5 ${
        column.state === "needs-you" && tickets.length > 0
          ? "border-accent/50"
          : "border-border/60"
      }`}
    >
      <header className="px-1 pb-2 pt-0.5">
        <h2 id={headingId} className="flex items-center gap-1.5 text-sm font-semibold text-foreground">
          <Icon name={COLUMN_ICONS[column.state]} className="size-4 shrink-0 text-accent" />
          <span className="min-w-0 flex-1 truncate">{column.label}</span>
          <Badge tone={column.state === "needs-you" && tickets.length > 0 ? "accent" : "muted"}>
            {tickets.length}
          </Badge>
        </h2>
        <p className="mt-1 text-xs leading-relaxed text-muted">{column.hint}</p>
      </header>
      {tickets.length === 0 ? (
        <p className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-xs leading-relaxed text-muted">
          {column.emptyText}
        </p>
      ) : (
        <ul className="space-y-2">
          {tickets.map((ticket) => (
            <li key={ticket.id}>
              <FactoryTicketCard ticket={ticket} columnLabel={column.label} actions={actions} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function FactoryTicketCard({
  ticket,
  columnLabel,
  actions,
}: {
  ticket: FactoryTicket;
  columnLabel: string;
  actions?: CardActions;
}) {
  const problems = factoryTicketProblems(ticket);
  const budget = factoryBudgetLabels(ticket.budget);
  return (
    <article
      aria-label={`${ticket.title} — ${columnLabel}${ticket.sample ? " (sample)" : ""}`}
      className="rounded-lg border border-border bg-canvas p-3 text-start shadow-sm"
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <Badge tone={ticket.state === "needs-you" ? "accent" : "muted"}>{columnLabel}</Badge>
        {ticket.sample && <Badge tone="muted">Sample</Badge>}
        {ticket.owner && <span className="text-xs text-muted">{ticket.owner}</span>}
        <span dir="ltr" className="bidi-isolate font-mono text-xs text-muted">
          {ticket.id}
        </span>
      </div>
      <h3 dir="auto" className="mt-2 text-sm font-medium leading-snug text-foreground">
        {ticket.title}
      </h3>
      <p dir="auto" className="mt-1 text-sm leading-relaxed text-muted">
        {ticket.outcome || "No outcome written yet."}
      </p>

      {ticket.state === "needs-you" && ticket.needsYouReason && (
        <p className="mt-2 flex items-start gap-1.5 rounded-md bg-accent/10 px-2 py-1.5 text-xs leading-relaxed text-foreground">
          <Icon name="bell" className="mt-0.5 size-3.5 shrink-0 text-accent" />
          <span dir="auto">{ticket.needsYouReason}</span>
        </p>
      )}
      {(ticket.state === "parked" || ticket.state === "killed") && ticket.statusNote && (
        <p className="mt-2 flex items-start gap-1.5 rounded-md bg-inset px-2 py-1.5 text-xs leading-relaxed text-foreground">
          <Icon
            name={ticket.state === "parked" ? "archive" : "stop"}
            className="mt-0.5 size-3.5 shrink-0 text-accent"
          />
          <span dir="auto">{ticket.statusNote}</span>
        </p>
      )}

      {ticket.constraints && ticket.constraints.length > 0 && (
        <ul className="mt-2 space-y-0.5 text-xs leading-relaxed text-muted">
          {ticket.constraints.map((constraint) => (
            <li key={constraint} dir="auto" className="flex gap-1.5">
              <span aria-hidden className="text-accent">·</span>
              <span>{constraint}</span>
            </li>
          ))}
        </ul>
      )}

      <dl className="mt-3 space-y-2 border-t border-border pt-2.5 text-xs">
        <div>
          <dt className="font-medium uppercase tracking-wide text-muted">Verify</dt>
          <dd
            dir="ltr"
            className="bidi-isolate mt-0.5 break-words rounded-md bg-inset px-2 py-1 font-mono text-xs text-foreground"
          >
            {ticket.verifyCommand || "—"}
          </dd>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <dt className="font-medium uppercase tracking-wide text-muted">Budget</dt>
          <dd className="flex flex-wrap gap-1">
            {budget.length > 0 ? (
              budget.map((label) => (
                <span
                  key={label}
                  dir="ltr"
                  className="bidi-isolate rounded-md border border-border bg-surface px-1.5 py-0.5 tabular-nums text-foreground"
                >
                  {label}
                </span>
              ))
            ) : (
              <span className="text-muted">not set</span>
            )}
          </dd>
        </div>
        {(ticket.attemptsUsed !== undefined || ticket.updatedAt !== undefined) && (
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted">
            {ticket.attemptsUsed !== undefined && (
              <span>
                {ticket.attemptsUsed} attempt{ticket.attemptsUsed === 1 ? "" : "s"} used
                {ticket.roundsUsed !== undefined
                  ? ` · ${ticket.roundsUsed} round${ticket.roundsUsed === 1 ? "" : "s"}`
                  : ""}
              </span>
            )}
            {ticket.updatedAt !== undefined && (
              <span dir="ltr" className="bidi-isolate tabular-nums">
                updated {new Date(ticket.updatedAt).toISOString().slice(0, 16).replace("T", " ")}Z
              </span>
            )}
          </div>
        )}
        {ticket.branch && (
          <div className="flex flex-wrap items-center gap-1.5">
            <dt className="font-medium uppercase tracking-wide text-muted">Branch</dt>
            <dd dir="ltr" className="bidi-isolate break-all font-mono text-foreground">
              {ticket.branch}
            </dd>
          </div>
        )}
      </dl>

      {problems.length > 0 && (
        <p role="alert" className="mt-2 flex items-start gap-1.5 text-xs leading-relaxed text-danger">
          <Icon name="alertTriangle" className="mt-0.5 size-3.5 shrink-0" />
          <span>Gate would reject: {problems.join(", ").toLowerCase()}.</span>
        </p>
      )}

      {actions && <TicketActions ticket={ticket} actions={actions} />}
    </article>
  );
}

function TicketActions({
  ticket,
  actions,
}: {
  ticket: FactoryTicket;
  actions: CardActions;
}) {
  const uid = useId();
  const [note, setNote] = useState("");
  const [exitCode, setExitCode] = useState("0");
  const [diffLines, setDiffLines] = useState("0");
  const [changedFiles, setChangedFiles] = useState("");
  const [attempts, setAttempts] = useState("1");
  const [rounds, setRounds] = useState("0");

  if (ticket.state === "merged" || ticket.state === "killed") return null;

  const noteField = (placeholder: string) => (
    <TextInput
      aria-label={`Note for ${ticket.title}`}
      value={note}
      onChange={(e) => setNote(e.currentTarget.value)}
      placeholder={placeholder}
      className="w-full"
    />
  );

  return (
    <div className="mt-3 space-y-2 border-t border-border pt-2.5">
      {ticket.state === "planned" && (
        <Button size="xs" variant="primary" onClick={() => actions.dispatch(ticket.id)}>
          Dispatch
        </Button>
      )}

      {(ticket.state === "building" || ticket.state === "proving") && (
        <>
          <div className="grid grid-cols-2 gap-1.5">
            <label className="text-xs text-muted" htmlFor={`${uid}-exit`}>
              Verify exit
              <TextInput
                id={`${uid}-exit`}
                type="number"
                value={exitCode}
                onChange={(e) => setExitCode(e.currentTarget.value)}
                className="mt-0.5 w-full"
              />
            </label>
            <label className="text-xs text-muted" htmlFor={`${uid}-diff`}>
              Diff lines
              <TextInput
                id={`${uid}-diff`}
                type="number"
                min="0"
                value={diffLines}
                onChange={(e) => setDiffLines(e.currentTarget.value)}
                className="mt-0.5 w-full"
              />
            </label>
            <label className="text-xs text-muted" htmlFor={`${uid}-attempts`}>
              Attempts (this report)
              <TextInput
                id={`${uid}-attempts`}
                type="number"
                min="0"
                value={attempts}
                onChange={(e) => setAttempts(e.currentTarget.value)}
                className="mt-0.5 w-full"
              />
            </label>
            <label className="text-xs text-muted" htmlFor={`${uid}-rounds`}>
              Rounds (this report)
              <TextInput
                id={`${uid}-rounds`}
                type="number"
                min="0"
                value={rounds}
                onChange={(e) => setRounds(e.currentTarget.value)}
                className="mt-0.5 w-full"
              />
            </label>
          </div>
          <TextInput
            aria-label={`Changed files for ${ticket.title}`}
            dir="ltr"
            value={changedFiles}
            onChange={(e) => setChangedFiles(e.currentTarget.value)}
            placeholder="Changed files, comma separated"
            className="w-full font-mono"
          />
          <div className="flex flex-wrap gap-1.5">
            <Button
              size="xs"
              variant="primary"
              onClick={() =>
                actions.submitEvidence(ticket.id, {
                  verifyExitCode: Number(exitCode),
                  diffLines: Number(diffLines),
                  changedFiles: changedFiles
                    .split(",")
                    .map((f) => f.trim())
                    .filter(Boolean),
                  attempts: Number(attempts),
                  rounds: Number(rounds),
                })
              }
            >
              Submit evidence
            </Button>
            {ticket.state === "proving" && (
              <Button size="xs" onClick={() => actions.requestOwner(ticket.id, note)}>
                Request owner
              </Button>
            )}
          </div>
          {noteField(
            ticket.state === "proving"
              ? "Owner decision needed / park reason"
              : "Park reason",
          )}
          <Button size="xs" variant="ghost" onClick={() => actions.park(ticket.id, note)}>
            Park
          </Button>
        </>
      )}

      {ticket.state === "needs-you" && (
        <>
          {noteField("Owner's merge word / park reason")}
          <div className="flex flex-wrap gap-1.5">
            <Button
              size="xs"
              variant="primary"
              onClick={() => actions.recordMerged(ticket.id, note)}
            >
              Record merged
            </Button>
            <Button size="xs" variant="ghost" onClick={() => actions.park(ticket.id, note)}>
              Park
            </Button>
          </div>
        </>
      )}

      {ticket.state === "parked" && (
        <>
          {noteField("What changed")}
          <Button size="xs" variant="primary" onClick={() => actions.unpark(ticket.id, note)}>
            Unpark
          </Button>
        </>
      )}
    </div>
  );
}
