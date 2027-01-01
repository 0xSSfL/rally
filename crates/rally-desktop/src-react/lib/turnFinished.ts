/**
 * Which `session.idle` events deserve a "Turn finished" notification.
 *
 * A session with subagent children idles while its children are still
 * working, and every child idles on its own — notifying on each idle
 * toasts for work that is not finished and then again for each child.
 * The gate: a child session (one with a `parentID`) never notifies for
 * itself; a parent that idles while any of its children are still busy
 * is deferred until its last busy child idles, then notifies once. A
 * session with no busy children notifies exactly as before.
 *
 * Busy state comes from the event stream (`session.execution.started`
 * marks busy; `session.idle`, the `session.execution.*` end events
 * (succeeded / failed / interrupted) and `session.deleted` clear it), so
 * a child that started before this gate mounted is only known once it
 * emits an event; parentage comes from the sessions list (or a
 * `parentID` hint on the event payload, e.g. `session.created`). A
 * session the list does not know yet is treated as a root, matching
 * the old behaviour.
 *
 * A deferred parent is capped: if a child never idles (hung, killed
 * without an event), {@link TurnFinishedGate.expire} releases the
 * parent notification after {@link PENDING_PARENT_TIMEOUT_MS} instead
 * of swallowing it forever. The caller schedules the expiry check.
 */

/** How long a deferred parent notification waits for busy children. */
export const PENDING_PARENT_TIMEOUT_MS = 10 * 60 * 1000;

export interface GateSession {
  id: string;
  parentID?: string | null;
}

export class TurnFinishedGate {
  /** Sessions known to be executing (started, not yet ended/idle). */
  private busy = new Set<string>();
  /** Deferred parents: session id → when it idled (ms epoch). */
  private pending = new Map<string, number>();
  /** Parentage learned from event payloads, ahead of the sessions list. */
  private parents = new Map<string, string>();

  private parentOf(sessionID: string, sessions: readonly GateSession[]): string | undefined {
    const listed = sessions.find((session) => session.id === sessionID)?.parentID;
    return listed ?? this.parents.get(sessionID);
  }

  /** Any busy descendant (child, grandchild, …) of `parentID`? */
  private hasBusyChild(parentID: string, sessions: readonly GateSession[]): boolean {
    for (const busyID of this.busy) {
      let current: string | undefined = busyID;
      const seen = new Set<string>();
      while (current && !seen.has(current)) {
        seen.add(current);
        current = this.parentOf(current, sessions);
        if (current === parentID) return true;
      }
    }
    return false;
  }

  /** True while `sessionID`'s notification is deferred on busy children. */
  hasPending(sessionID: string): boolean {
    return this.pending.has(sessionID);
  }

  /** When `sessionID`'s notification was deferred (ms epoch), if it is. */
  pendingSince(sessionID: string): number | undefined {
    return this.pending.get(sessionID);
  }

  /**
   * Feed one server event. Returns the session id whose "Turn
   * finished" notification should fire now (the idling root itself, or
   * a deferred parent whose last busy child just idled), else null.
   */
  handle(
    type: string,
    sessionID: string | undefined,
    sessions: readonly GateSession[],
    now: number = Date.now(),
    parentIDHint?: string,
  ): string | null {
    if (!sessionID) return null;
    if (parentIDHint) this.parents.set(sessionID, parentIDHint);

    if (type === "session.execution.started") {
      this.busy.add(sessionID);
      // A parent starting a new turn supersedes its deferred toast;
      // its next idle re-evaluates against the then-busy children.
      this.pending.delete(sessionID);
      return null;
    }
    // Busy-clearing events: the session stopped executing. Only
    // `session.idle` can notify for a root (below) — succeeded /
    // interrupted / deleted merely clear busy state, so a child ending
    // any of those ways still releases a deferred parent, while a root
    // ending that way toasts only when its idle arrives, as before.
    if (
      type !== "session.idle" &&
      type !== "session.execution.succeeded" &&
      type !== "session.execution.failed" &&
      type !== "session.execution.interrupted" &&
      type !== "session.deleted"
    ) {
      return null;
    }

    this.busy.delete(sessionID);
    const parentID = this.parentOf(sessionID, sessions);
    if (parentID) {
      // Child: never notifies for itself. It may release a deferred
      // ancestor once no descendant of that ancestor is still busy
      // and the ancestor itself is idle.
      let ancestor: string | undefined = parentID;
      const seen = new Set<string>();
      while (ancestor && !seen.has(ancestor)) {
        seen.add(ancestor);
        if (
          this.pending.has(ancestor) &&
          !this.busy.has(ancestor) &&
          !this.hasBusyChild(ancestor, sessions)
        ) {
          this.pending.delete(ancestor);
          return ancestor;
        }
        ancestor = this.parentOf(ancestor, sessions);
      }
      return null;
    }

    if (type === "session.deleted") {
      // A deleted root's deferred toast dies with it; no notification
      // for a session that no longer exists.
      this.pending.delete(sessionID);
      return null;
    }
    if (type !== "session.idle") return null;
    if (this.hasBusyChild(sessionID, sessions)) {
      // Children still working: defer until the last one idles (or
      // the pending timeout releases it via expire()).
      if (!this.pending.has(sessionID)) this.pending.set(sessionID, now);
      return null;
    }
    this.pending.delete(sessionID);
    return sessionID;
  }

  /**
   * Release deferred parents that have waited at least
   * {@link PENDING_PARENT_TIMEOUT_MS} (a child that never idles must
   * not swallow the notification). Returns the ids to notify now.
   */
  expire(now: number = Date.now()): string[] {
    const due: string[] = [];
    for (const [sessionID, since] of this.pending) {
      if (now - since >= PENDING_PARENT_TIMEOUT_MS) {
        this.pending.delete(sessionID);
        due.push(sessionID);
      }
    }
    return due;
  }
}

/**
 * Expiry timers for deferred parents, one per session, kept in sync
 * with the gate. `sync(sessionID)` after every gate event is the whole
 * contract: a still-deferred parent gets a timer for its own deadline
 * (re-deferral replaces the old timer, so the cap is measured from the
 * latest deferral), and a released or superseded parent's timer is
 * cleared instead of lingering. As a backstop, a timer that fires
 * while its session is still deferred (a sync was missed, or the
 * deferral is newer than the timer) reschedules itself for the real
 * deadline rather than dropping the cap — a hung child can never
 * swallow the toast indefinitely.
 */
export class PendingExpiryScheduler {
  private timers = new Map<string, ReturnType<typeof setTimeout>>();
  private gate: TurnFinishedGate;
  private onDue: (sessionID: string) => void;
  private now: () => number;

  constructor(
    gate: TurnFinishedGate,
    onDue: (sessionID: string) => void,
    now: () => number = Date.now,
  ) {
    this.gate = gate;
    this.onDue = onDue;
    this.now = now;
  }

  /** (Re)schedule `sessionID`'s expiry if deferred; clear it if not. */
  sync(sessionID: string): void {
    this.clear(sessionID);
    const since = this.gate.pendingSince(sessionID);
    if (since === undefined) return;
    // Fire just past the cap so expire() sees the deferral as due.
    const delay = Math.max(50, since + PENDING_PARENT_TIMEOUT_MS + 50 - this.now());
    const timer = setTimeout(() => {
      this.timers.delete(sessionID);
      for (const due of this.gate.expire(this.now())) this.onDue(due);
      // Still deferred (newer deferral than this timer, or a missed
      // sync): keep the cap alive for the real deadline.
      if (this.gate.hasPending(sessionID)) this.sync(sessionID);
    }, delay);
    this.timers.set(sessionID, timer);
  }

  /** Drop `sessionID`'s timer, if any (released / superseded / gone). */
  clear(sessionID: string): void {
    const timer = this.timers.get(sessionID);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.timers.delete(sessionID);
    }
  }

  /** Drop every timer (component unmount). */
  clearAll(): void {
    for (const sessionID of [...this.timers.keys()]) this.clear(sessionID);
  }
}
