/**
 * Compact strip above the composer: queued/steering follow-ups, pending
 * structured questions from the agent, and the `/btw` side-thread entry.
 *
 * Queue vs steer: every follow-up row is labelled with its delivery —
 * "Steer" (delivered into the running turn at its next step) or "Queued"
 * (runs after the turn) — and can be flipped in place through
 * `PATCH /session/{id}/inbox/{inboxID}`, which keeps attachments. The
 * parent may pass `delivery` per item; when it does not, this component
 * enriches rows from the server inbox itself (the active session is read
 * from `lib/activeSession.ts`), so the distinction shows without the
 * composer changing.
 *
 * Questions: pending forms for the active session are polled and rendered
 * as cards (options, free text, multiselect). Secret fields are masked
 * password inputs, never written to storage or drafts, and cleared from
 * state the moment the answer is sent or dismissed; the server redacts
 * them from events, state reads and tool output.
 *
 * `/btw`: the strip's side-thread input forks the thread (context copied,
 * main untouched) and sends the question there. The composer can also
 * route a typed `/btw …` draft through `parseBtwCommand` +
 * `createBtwThread` from `lib/steer.ts`.
 *
 * Cancelling a queued row is optimistic-but-honest: the row stays, dimmed
 * and labelled "Cancelling…", until the server's inbox no longer lists
 * it. There is no server API to edit a queued prompt in place, so
 * `onEdit` loads the text back into the composer and cancels the row.
 */
import { useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";

import { useActiveSession } from "../lib/activeSession";
import { errorMessage, listSessionInbox } from "../lib/api";
import {
  buildAnswer,
  dismissQuestion,
  emptyFieldValue,
  hasSecretField,
  listSessionQuestions,
  replyToQuestion,
  type FieldValue,
  type PendingQuestion,
  type QuestionField,
} from "../lib/questions";
import {
  createBtwThread,
  deliveryHint,
  deliveryLabel,
  isDelivery,
  otherDelivery,
  parseBtwCommand,
  setInboxDelivery,
  type Delivery,
} from "../lib/steer";
import { Icon } from "./icons";

export interface QueuedPrompt {
  id: string;
  text?: string;
  /** Attachment file names carried by the queued payload, when known. */
  files?: string[];
  /** Sent locally but not yet confirmed in the server inbox. */
  pending?: boolean;
  /** `steer` = into the running turn; `queue` = after it. Enriched from
   *  the server inbox when the parent does not pass it. */
  delivery?: Delivery;
}

/** How long a cancelling row waits for the server before re-arming. */
const CANCEL_CONFIRM_MS = 6_000;
/** Poll cadence for pending questions / inbox delivery enrichment. */
const STRIP_POLL_MS = 3_000;

// ---------------------------------------------------------------------------
// Structured question card
// ---------------------------------------------------------------------------

function QuestionFieldView({
  field,
  value,
  missing,
  onChange,
}: {
  field: QuestionField;
  value: FieldValue;
  missing: boolean;
  onChange: (value: FieldValue) => void;
}) {
  const multi = field.type === "multiselect";
  const toggle = (option: string) => {
    if (multi) {
      onChange({
        ...value,
        selected: value.selected.includes(option)
          ? value.selected.filter((entry) => entry !== option)
          : [...value.selected, option],
      });
    } else {
      onChange({ selected: value.selected[0] === option ? [] : [option], custom: "" });
    }
  };
  return (
    <fieldset className="min-w-0">
      {(field.title || field.description) && (
        <legend className="float-none w-full">
          {field.title && (
            <span className="text-3xs font-medium uppercase tracking-wide text-muted">
              {field.title}
              {field.required ? " *" : ""}
            </span>
          )}
          {field.description && (
            <span dir="auto" className="block text-2xs text-foreground">
              {field.description}
            </span>
          )}
        </legend>
      )}
      {field.options.length > 0 && (
        <div className="mt-1 flex flex-wrap gap-1" role={multi ? "group" : "radiogroup"}>
          {field.options.map((option) => {
            const active = value.selected.includes(option.value) && value.custom.trim() === "";
            return (
              <button
                key={option.value}
                type="button"
                role={multi ? "checkbox" : "radio"}
                aria-checked={active}
                title={option.description}
                onClick={() => toggle(option.value)}
                className={`inline-flex min-h-6 items-center gap-1 rounded-md border px-2 py-0.5 text-2xs outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                  active
                    ? "border-accent/60 bg-accent/15 text-foreground"
                    : "border-border bg-canvas text-muted hover:text-foreground"
                }`}
              >
                {active && <Icon name="check" className="size-3 shrink-0" />}
                <span dir="auto">{option.label}</span>
              </button>
            );
          })}
        </div>
      )}
      {field.custom && (
        <input
          type={field.secret ? "password" : "text"}
          dir={field.secret ? "ltr" : "auto"}
          value={value.custom}
          autoComplete={field.secret ? "off" : undefined}
          autoCapitalize="off"
          spellCheck={field.secret ? false : undefined}
          data-1p-ignore={field.secret || undefined}
          aria-label={
            field.secret
              ? `${field.title ?? "Secret"} (masked, not stored)`
              : (field.description ?? field.title ?? "Your answer")
          }
          aria-invalid={missing || undefined}
          placeholder={
            field.placeholder ??
            (field.secret
              ? "Type the secret — masked, not stored"
              : field.options.length > 0
                ? "Or type your own answer…"
                : "Your answer…")
          }
          onChange={(event) => onChange({ ...value, custom: event.target.value })}
          className={`mt-1 h-7 w-full rounded-md border bg-canvas px-2 text-2xs text-foreground outline-none placeholder:text-muted focus:border-accent/60 ${
            missing ? "border-danger/60" : "border-border"
          }`}
        />
      )}
      {missing && <p className="mt-0.5 text-3xs text-danger">This answer is required.</p>}
    </fieldset>
  );
}

function QuestionCard({
  question,
  onSettled,
}: {
  question: PendingQuestion;
  onSettled: (id: string) => void;
}) {
  const [values, setValues] = useState<Record<string, FieldValue>>({});
  const [missing, setMissing] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const secret = hasSecretField(question);

  // Secret answers live only in this state and are dropped on settle or
  // unmount — never in storage, drafts or the prompt history.
  const clearSecrets = useCallback(() => {
    setValues((current) => {
      const next = { ...current };
      for (const field of question.fields) {
        if (field.secret) next[field.key] = emptyFieldValue();
      }
      return next;
    });
  }, [question.fields]);
  useEffect(() => clearSecrets, [clearSecrets]);

  const submit = async () => {
    const built = buildAnswer(question.fields, values);
    if (!built.ok) {
      setMissing(new Set(built.missing));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await replyToQuestion(question.sessionId, question.id, built.answer);
      clearSecrets();
      onSettled(question.id);
    } catch (cause) {
      // Keep the card (and the typed secret) so the user can retry; the
      // error text comes from the server and never echoes the answer.
      setError(errorMessage(cause));
      setBusy(false);
    }
  };

  const dismiss = async () => {
    setBusy(true);
    setError(null);
    try {
      await dismissQuestion(question.sessionId, question.id);
      clearSecrets();
      onSettled(question.id);
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
  };

  return (
    <section
      aria-label="Question from the agent"
      data-question-card={question.id}
      className="rounded-lg border border-accent/40 bg-canvas/60 p-2"
    >
      <div className="flex items-center gap-1.5 text-3xs font-medium uppercase tracking-wide text-muted">
        <Icon name="chat" className="size-3" />
        {question.title}
        {secret && (
          <span className="inline-flex items-center gap-1 rounded border border-border/60 px-1 py-px normal-case tracking-normal">
            <Icon name="key" className="size-3" />
            secret · masked · not stored
          </span>
        )}
      </div>
      <div className="mt-1.5 flex flex-col gap-2">
        {question.fields.map((field) => (
          <QuestionFieldView
            key={field.key}
            field={field}
            value={values[field.key] ?? emptyFieldValue()}
            missing={missing.has(field.key)}
            onChange={(value) => {
              setValues((current) => ({ ...current, [field.key]: value }));
              setMissing((current) => {
                if (!current.has(field.key)) return current;
                const next = new Set(current);
                next.delete(field.key);
                return next;
              });
            }}
          />
        ))}
      </div>
      {secret && (
        <p className="mt-1.5 text-3xs text-muted">
          The secret is masked while typing and is not saved in history or logs; the agent
          receives a redacted placeholder, not the value.
        </p>
      )}
      {error && (
        <p role="alert" className="mt-1.5 text-3xs text-danger">
          {error}
        </p>
      )}
      <div className="mt-2 flex items-center gap-1.5">
        <span className="min-w-0 flex-1" />
        <button
          type="button"
          disabled={busy}
          onClick={() => void dismiss()}
          className="inline-flex h-7 items-center rounded-md px-2.5 text-11 font-medium text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-40"
        >
          Dismiss
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => void submit()}
          className="inline-flex h-7 items-center gap-1.5 rounded-md bg-accent px-2.5 text-11 font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
        >
          <Icon name="send" className="size-3" />
          {busy ? "Sending…" : "Answer"}
        </button>
      </div>
    </section>
  );
}

// ---------------------------------------------------------------------------
// Strip
// ---------------------------------------------------------------------------

export function PromptQueue({
  items = [],
  onCancel,
  onEdit,
  sessionId: sessionIdProp,
  busy = false,
}: {
  items?: QueuedPrompt[];
  onCancel?: (id: string) => void;
  onEdit?: (item: QueuedPrompt) => void;
  /** Defaults to the route's active session. */
  sessionId?: string;
  /** A turn is running (shows the /btw entry even with an empty queue). */
  busy?: boolean;
}) {
  const navigate = useNavigate();
  const activeSession = useActiveSession();
  const sessionId = sessionIdProp ?? activeSession?.id;

  // Rows whose cancel was requested but which the server still lists.
  const [cancelling, setCancelling] = useState<ReadonlySet<string>>(new Set());
  const timers = useRef(new Map<string, number>());
  // Delivery enriched from the server inbox + optimistic flips.
  const [deliveries, setDeliveries] = useState<Readonly<Record<string, Delivery>>>({});
  const [questions, setQuestions] = useState<PendingQuestion[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const [btwText, setBtwText] = useState("");
  const [btwBusy, setBtwBusy] = useState(false);
  const [btwThread, setBtwThread] = useState<{ id: string; via: "fork" | "fresh" } | null>(null);

  useEffect(() => {
    const present = new Set(items.map((item) => item.id));
    setCancelling((current) => {
      const next = new Set([...current].filter((id) => present.has(id)));
      return next.size === current.size ? current : next;
    });
    for (const [id, timer] of timers.current) {
      if (!present.has(id)) {
        window.clearTimeout(timer);
        timers.current.delete(id);
      }
    }
  }, [items]);

  useEffect(
    () => () => {
      for (const timer of timers.current.values()) window.clearTimeout(timer);
      timers.current.clear();
    },
    [],
  );

  // Poll pending questions, and enrich row delivery from the inbox when
  // the parent did not supply it. Silent: a failed poll keeps the last
  // good state instead of flickering the strip away.
  useEffect(() => {
    if (!sessionId) {
      setQuestions([]);
      return;
    }
    let live = true;
    const poll = async () => {
      if (document.hidden) return;
      try {
        const pending = await listSessionQuestions(sessionId);
        if (live) {
          // Only replace state when the pending set actually changed:
          // re-rendering the card every poll would churn the inputs a
          // user is typing into (a masked secret especially).
          setQuestions((current) =>
            JSON.stringify(current) === JSON.stringify(pending) ? current : pending,
          );
        }
      } catch {
        // Older server without forms, or a transient failure: keep state.
      }
      try {
        const inbox = await listSessionInbox(sessionId);
        if (!live) return;
        setDeliveries((current) => {
          const next = { ...current };
          for (const row of inbox) {
            if (isDelivery(row.delivery)) next[row.id] = row.delivery;
          }
          return next;
        });
      } catch {
        // Delivery labels fall back to the parent's values / "Queued".
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), STRIP_POLL_MS);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [sessionId]);

  const deliveryOf = (item: QueuedPrompt): Delivery =>
    deliveries[item.id] ?? item.delivery ?? "queue";

  const flipDelivery = async (item: QueuedPrompt) => {
    if (!sessionId || item.pending) return;
    const from = deliveryOf(item);
    const to = otherDelivery(from);
    setDeliveries((current) => ({ ...current, [item.id]: to }));
    setNotice(null);
    try {
      await setInboxDelivery(sessionId, item.id, to);
    } catch (cause) {
      setDeliveries((current) => ({ ...current, [item.id]: from }));
      setNotice(`Could not switch to ${deliveryLabel(to).toLowerCase()}: ${errorMessage(cause)}`);
    }
  };

  const openBtw = async () => {
    const parsed = parseBtwCommand(btwText) ?? { question: btwText.trim() };
    if (!activeSession || parsed.question.length === 0 || btwBusy) return;
    setBtwBusy(true);
    setNotice(null);
    try {
      const thread = await createBtwThread(activeSession, parsed.question);
      setBtwThread({ id: thread.session.id, via: thread.via });
      setBtwText("");
    } catch (cause) {
      setNotice(`Could not open the side thread: ${errorMessage(cause)}`);
    } finally {
      setBtwBusy(false);
    }
  };

  const requestCancel = (id: string) => {
    if (!onCancel || cancelling.has(id)) return;
    setCancelling((current) => new Set(current).add(id));
    const timer = window.setTimeout(() => {
      timers.current.delete(id);
      setCancelling((current) => {
        const next = new Set(current);
        next.delete(id);
        return next;
      });
    }, CANCEL_CONFIRM_MS);
    timers.current.set(id, timer);
    onCancel(id);
  };

  const showBtw = Boolean(activeSession) && (items.length > 0 || busy || btwThread !== null);
  if (items.length === 0 && questions.length === 0 && !showBtw && !notice) return null;

  const steerCount = items.filter((item) => deliveryOf(item) === "steer").length;

  return (
    <div className="flex w-full flex-col gap-1.5 rounded-xl border border-border bg-surface/60 p-1.5">
      {questions.map((question) => (
        <QuestionCard
          key={question.id}
          question={question}
          onSettled={(id) =>
            setQuestions((current) => current.filter((entry) => entry.id !== id))
          }
        />
      ))}

      {items.length > 0 && (
        <>
          <div className="flex items-center gap-1.5 px-1 text-3xs font-medium uppercase tracking-wide text-muted">
            <Icon name="clock" className="size-3" />
            Follow-ups
            <span className="text-muted">{items.length}</span>
            {steerCount > 0 && (
              <span className="inline-flex items-center gap-1 normal-case tracking-normal text-accent">
                <Icon name="bolt" className="size-3" />
                {steerCount} steering
              </span>
            )}
          </div>
          <ul className="flex max-h-32 flex-col gap-0.5 overflow-y-auto">
            {items.map((item) => {
              const files = item.files ?? [];
              const label =
                item.text ?? (files.length > 0 ? "(attachment only)" : item.id.slice(0, 8));
              const isCancelling = cancelling.has(item.id);
              const delivery = deliveryOf(item);
              const stateLabel = isCancelling
                ? "Cancelling…"
                : item.pending
                  ? "Sending…"
                  : null;
              return (
                <li
                  key={item.id}
                  aria-busy={isCancelling || item.pending || undefined}
                  className={`group flex min-h-7 items-center gap-2 rounded-md px-1.5 py-1 hover:bg-raised ${
                    isCancelling ? "opacity-50" : ""
                  }`}
                >
                  <span
                    title={deliveryHint(delivery)}
                    className={`inline-flex shrink-0 items-center gap-1 rounded px-1 py-px text-3xs font-medium ${
                      delivery === "steer"
                        ? "bg-accent/15 text-accent"
                        : "bg-raised text-muted"
                    }`}
                  >
                    <Icon name={delivery === "steer" ? "bolt" : "clock"} className="size-3" />
                    {deliveryLabel(delivery)}
                  </span>
                  <span
                    dir="auto"
                    className="min-w-0 flex-1 truncate text-2xs text-foreground"
                    title={item.text ?? label}
                  >
                    {label}
                  </span>
                  {files.length > 0 && (
                    <span
                      className="flex shrink-0 items-center gap-1 rounded border border-border/60 px-1 py-px text-3xs text-muted"
                      title={files.join(", ")}
                    >
                      <Icon name="paperclip" className="size-3" />
                      {files.length === 1 ? (
                        <span dir="ltr" className="bidi-isolate max-w-28 truncate">
                          {files[0]}
                        </span>
                      ) : (
                        `${files.length} files`
                      )}
                    </span>
                  )}
                  {stateLabel && (
                    <span className="shrink-0 text-3xs text-muted" role="status">
                      {stateLabel}
                    </span>
                  )}
                  {sessionId && !item.pending && (
                    <button
                      type="button"
                      aria-label={
                        delivery === "steer"
                          ? `Queue instead of steering: ${label}`
                          : `Steer the running turn with: ${label}`
                      }
                      title={
                        delivery === "steer"
                          ? "Queue instead — run after the current turn"
                          : "Steer now — deliver into the running turn"
                      }
                      disabled={isCancelling}
                      onClick={() => void flipDelivery(item)}
                      className="inline-flex h-5 shrink-0 items-center gap-1 rounded px-1 text-3xs text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                    >
                      <Icon name={delivery === "steer" ? "clock" : "bolt"} className="size-3" />
                      {delivery === "steer" ? "Queue" : "Steer"}
                    </button>
                  )}
                  {onEdit && item.text !== undefined && !item.pending && (
                    <button
                      type="button"
                      aria-label={`Edit queued prompt: ${item.text}`}
                      title={
                        files.length > 0
                          ? "Edit in composer (queued attachments do not carry over)"
                          : "Edit in composer"
                      }
                      disabled={isCancelling}
                      onClick={() => onEdit(item)}
                      className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                    >
                      <Icon name="edit" className="size-3" />
                    </button>
                  )}
                  {onCancel && !item.pending && (
                    <button
                      type="button"
                      aria-label={`Cancel queued prompt: ${label}`}
                      title="Cancel queued prompt"
                      disabled={isCancelling}
                      onClick={() => requestCancel(item.id)}
                      className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                    >
                      <Icon name="x" className="size-3" />
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}

      {showBtw && (
        <div className="flex items-center gap-1.5 px-1">
          <span
            className="inline-flex shrink-0 items-center gap-1 text-3xs font-medium text-muted"
            title="Ask in a side thread forked from this one — the main thread is not touched"
          >
            <Icon name="split" className="size-3" />
            /btw
          </span>
          <input
            dir="auto"
            value={btwText}
            aria-label="Side-thread question (/btw)"
            placeholder="Ask aside — main thread stays untouched…"
            onChange={(event) => setBtwText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                void openBtw();
              }
            }}
            className="h-7 min-w-0 flex-1 rounded-md border border-border bg-canvas px-2 text-2xs text-foreground outline-none placeholder:text-muted focus:border-accent/60"
          />
          <button
            type="button"
            disabled={btwBusy || btwText.trim().length === 0}
            onClick={() => void openBtw()}
            className="inline-flex h-7 shrink-0 items-center rounded-md border border-border bg-raised px-2.5 text-11 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
          >
            {btwBusy ? "Opening…" : "Side thread"}
          </button>
        </div>
      )}

      {btwThread && (
        <div className="flex items-center gap-1.5 px-1 text-3xs text-muted" role="status">
          <Icon name="check" className="size-3 shrink-0 text-success" />
          <span className="min-w-0 flex-1 truncate">
            Side thread opened ({btwThread.via === "fork" ? "forked with context" : "fresh thread"})
            — this thread was not touched.
          </span>
          <button
            type="button"
            onClick={() =>
              void navigate({ to: "/thread/$id", params: { id: btwThread.id } })
            }
            className="shrink-0 font-medium text-accent outline-none hover:underline"
          >
            Open it
          </button>
          <button
            type="button"
            aria-label="Dismiss side-thread notice"
            onClick={() => setBtwThread(null)}
            className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground"
          >
            <Icon name="x" className="size-3" />
          </button>
        </div>
      )}

      {notice && (
        <p role="alert" className="px-1 text-3xs text-danger">
          {notice}
        </p>
      )}
    </div>
  );
}
