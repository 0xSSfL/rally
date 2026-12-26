/**
 * Queued follow-up identity: one client-generated prompt id per send
 * attempt, reused verbatim on a retry of the same draft.
 *
 * The server already reconciles a prompt by id (`Session::prompt`): the
 * same id admitted twice — or retried after the response was lost —
 * returns the existing inbox row / delivered message instead of creating
 * a second one. The desktop client never sent an id, so a double submit
 * (Enter + click before the `sending` state re-rendered) or a manual
 * retry after an ambiguous failure created two distinct queued rows
 * with the same text, and the pending-row confirmation matched by text
 * count, which both duplicates and hides rows when identical texts
 * drain at different times. Keying everything by the prompt id fixes
 * both: the pending row, the server inbox row and the delivered
 * transcript message all share one identity.
 */

export interface QueueRow {
  id: string;
  text?: string;
  files?: string[];
  pending?: boolean;
}

/** `msg_` + 26 base62 chars, the server's own message-id shape. */
export function newPromptId(
  random: () => number = () => {
    if (typeof globalThis.crypto?.getRandomValues === "function") {
      const bytes = new Uint8Array(1);
      globalThis.crypto.getRandomValues(bytes);
      return (bytes[0] ?? 0) / 256;
    }
    return Math.random();
  },
): string {
  const chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
  let body = "";
  for (let i = 0; i < 26; i += 1) {
    body += chars[Math.min(61, Math.floor(random() * 62))];
  }
  return `msg_${body}`;
}

export interface PromptAttempt {
  /** Signature of the draft this id was minted for. */
  signature: string;
  id: string;
}

/**
 * The id for this send: the previous attempt's id when the draft is
 * unchanged (a retry after a failed/lost response must reconcile on the
 * server, not enqueue a copy), a fresh id for a new or edited draft
 * (reusing the id with different text would silently return the old
 * prompt). Callers clear the attempt after a confirmed success so
 * intentionally sending the same text again is a new prompt.
 */
export function promptAttemptId(
  previous: PromptAttempt | null,
  signature: string,
  makeId: () => string = newPromptId,
): PromptAttempt {
  if (previous && previous.signature === signature) return previous;
  return { signature, id: makeId() };
}

/**
 * Rows to show above the composer: server inbox rows, plus local
 * pending rows the server has not confirmed yet. A pending row whose id
 * is already in the inbox (confirmed) or already delivered into the
 * transcript (steered into the running turn / drained after it failed)
 * is the same prompt, never a second row — matching is by id, so two
 * intentionally identical texts with distinct ids both stay visible.
 */
export function mergeQueueRows<T extends QueueRow>(
  queued: readonly T[],
  pending: readonly T[],
  deliveredIds: ReadonlySet<string> = new Set(),
): T[] {
  const confirmed = new Set(queued.map((row) => row.id));
  return [
    ...queued,
    ...pending.filter((row) => !confirmed.has(row.id) && !deliveredIds.has(row.id)),
  ];
}

/** Pending rows still unconfirmed: not in the inbox, not delivered. */
export function unconfirmedPending<T extends QueueRow>(
  pending: readonly T[],
  queued: readonly QueueRow[],
  deliveredIds: ReadonlySet<string> = new Set(),
): T[] {
  const confirmed = new Set(queued.map((row) => row.id));
  return pending.filter((row) => !confirmed.has(row.id) && !deliveredIds.has(row.id));
}
