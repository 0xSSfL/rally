/**
 * Steering vs queueing, and `/btw` side threads.
 *
 * The server inbox already distinguishes the two deliveries
 * (`SessionInboxDelivery: "steer" | "queue"`): a queued prompt waits for
 * the running turn to finish, a steered prompt is delivered into the
 * running turn at its next step. A queued row can be promoted/demoted in
 * place with `PATCH /api/session/{id}/inbox/{inboxID}` — no cancel/resend,
 * so attachments survive the switch. What was missing in the GUI is the
 * distinction itself: every follow-up looked the same and landed as
 * whatever the server defaulted to.
 *
 * `/btw <question>` opens a side thread: a fork of the current thread
 * (full context, linked to the original, no subagent report back), the
 * question sent there, and the main thread left completely untouched —
 * its running turn, queue and transcript do not change. When forking is
 * impossible (empty thread), a fresh session in the same directory with a
 * `btwFrom` metadata link is created instead, and the UI says which one
 * happened.
 */
import { api, type SessionInfo } from "./api";
import { forkSession } from "./turns";

export type Delivery = "steer" | "queue";

/** How a submit chord maps to a delivery while a turn is running. */
export function resolveDelivery(input: {
  busy: boolean;
  /** The user pressed the "steer" chord (Mod+Enter) rather than plain send. */
  steerChord: boolean;
}): Delivery {
  // Idle: delivery is meaningless (the prompt starts a turn at once);
  // "queue" is the server's ordinary path.
  if (!input.busy) return "queue";
  return input.steerChord ? "steer" : "queue";
}

export function deliveryLabel(delivery: Delivery): string {
  return delivery === "steer" ? "Steer" : "Queued";
}

export function deliveryHint(delivery: Delivery): string {
  return delivery === "steer"
    ? "Delivered into the running turn at its next step"
    : "Runs after the current turn finishes";
}

/** The opposite delivery, for the promote/demote toggle. */
export function otherDelivery(delivery: Delivery): Delivery {
  return delivery === "steer" ? "queue" : "steer";
}

export function isDelivery(value: unknown): value is Delivery {
  return value === "steer" || value === "queue";
}

// ---------------------------------------------------------------------------
// /btw parsing (pure)
// ---------------------------------------------------------------------------

export interface BtwCommand {
  question: string;
}

/**
 * Parse a composer draft as a side-thread command: `/btw <question>` or
 * `/side <question>` at the very start. Returns null for anything else —
 * including a bare `/btw` with no question, which the composer should
 * treat as ordinary text (or prompt for the question) rather than
 * opening an empty thread.
 */
export function parseBtwCommand(text: string): BtwCommand | null {
  const match = /^\/(?:btw|side)(?:\s+([\s\S]+))?$/.exec(text.trim());
  if (!match) return null;
  const question = (match[1] ?? "").trim();
  if (question.length === 0) return null;
  return { question };
}

/** Side-thread title: short, recognisable in the sidebar, question-led. */
export function btwTitle(question: string): string {
  const oneLine = question.replace(/\s+/g, " ").trim();
  const clipped = oneLine.length > 60 ? `${oneLine.slice(0, 57)}…` : oneLine;
  return `btw: ${clipped}`;
}

// ---------------------------------------------------------------------------
// Server calls
// ---------------------------------------------------------------------------

/**
 * `PATCH /api/session/{id}/inbox/{inboxID}` — promote a queued prompt to
 * steering, or demote a steering prompt back to the queue, in place.
 */
export async function setInboxDelivery(
  sessionId: string,
  inboxId: string,
  delivery: Delivery,
): Promise<void> {
  await api<void>(
    `/session/${encodeURIComponent(sessionId)}/inbox/${encodeURIComponent(inboxId)}`,
    { method: "PATCH", body: { delivery } },
  );
}

/**
 * `POST /api/session/{id}/prompt` with an explicit delivery. Used for
 * steering a running turn and for the first prompt of a side thread.
 * Throws on failure (unlike `sendPrompt`'s boolean) so callers can keep
 * the user's text and say why.
 */
export async function sendPromptWithDelivery(
  sessionId: string,
  text: string,
  delivery: Delivery,
  id?: string,
): Promise<void> {
  await api<unknown>(`/session/${encodeURIComponent(sessionId)}/prompt`, {
    method: "POST",
    body: { text, delivery, ...(id ? { id } : {}) },
  });
}

export interface BtwThread {
  session: SessionInfo;
  /** `fork` = context copied; `fresh` = new empty thread, same directory. */
  via: "fork" | "fresh";
}

/**
 * Open a `/btw` side thread for `question` and send the question there.
 * The main session is never written to: no prompt, no inbox row, no
 * title change. The side thread is retitled `btw: …` best-effort — a
 * failed retitle does not fail the thread.
 */
export async function createBtwThread(
  main: SessionInfo,
  question: string,
): Promise<BtwThread> {
  let session: SessionInfo;
  let via: BtwThread["via"];
  try {
    session = await forkSession(main.id);
    via = "fork";
  } catch {
    // Empty thread (nothing to fork) or an older server: a fresh session
    // in the same place, linked by metadata instead of by fork parentage.
    // Deliberately no `parentID`: that is subagent semantics and would
    // report back into the main thread — exactly what /btw must not do.
    session = await api<SessionInfo>("/session", {
      method: "POST",
      body: {
        title: btwTitle(question),
        ...(main.agent ? { agent: main.agent } : {}),
        ...(main.model ? { model: main.model } : {}),
        ...(main.location?.directory
          ? { location: { directory: main.location.directory } }
          : {}),
        metadata: { btwFrom: main.id },
      },
    });
    via = "fresh";
  }
  await sendPromptWithDelivery(session.id, question, "queue");
  if (via === "fork") {
    await api<void>(`/session/${encodeURIComponent(session.id)}`, {
      method: "PATCH",
      body: { title: btwTitle(question) },
    }).catch(() => undefined);
  }
  return { session, via };
}
