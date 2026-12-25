/** Scheduler (automations) domain logic: wire types, validation, labels. Pure/testable. */

export type SchedulerTrigger =
  | { type: "at"; at: string; tz?: string }
  | { type: "every"; every: string; tz?: string }
  | { type: "cron"; cron: string; tz?: string }
  | { type: "event"; server?: string; event?: string; args?: unknown };

export type SchedulerAction =
  | { type: "prompt"; prompt: string; to?: { session?: string; subagent?: string } }
  | { type: "shell"; command: string }
  | { type: "code"; code: string; args?: unknown };

export interface SchedulerAutomation {
  id: string;
  name: string;
  projectID?: string;
  sessionID?: string;
  directory: string;
  trigger: SchedulerTrigger;
  tz: string;
  action: SchedulerAction;
  expires?: number;
  status: "active" | "paused" | "done" | string;
  nextDueAt?: number;
  runCount: number;
  lastRunAt?: number;
  lastOutcome?: string;
  lastOutput?: string;
  time?: { created: number; updated: number };
  [key: string]: unknown;
}

export interface SchedulerDirectory { directory: string; enabled: boolean; exists: boolean }
export interface SchedulerList { automations: SchedulerAutomation[]; directories: SchedulerDirectory[] }

export interface SchedulerHistoryEntry {
  id: string;
  automationID: string;
  run: number;
  source: "scheduled" | "manual" | "event" | string;
  outcome: string;
  output?: string | null;
  startedAt: number;
  finishedAt?: number | null;
  synthesized?: boolean;
}

export interface SchedulerInput {
  name: string;
  sessionID?: string;
  directory?: string;
  trigger: SchedulerTrigger;
  action: SchedulerAction;
  expires?: string;
}

export function validateSchedulerInput(input: SchedulerInput, nowMs = Date.now()): string | null {
  if (!input.name.trim()) return "Give the schedule a name.";
  const t = input.trigger;
  if (t.type === "event") return "Event automations are created from a session tool call, not the scheduler form.";
  if (!t.tz?.trim()) return "Choose a time zone.";
  try { Intl.DateTimeFormat(undefined, { timeZone: t.tz }); } catch { return `Unknown time zone: ${t.tz}`; }
  if (t.type === "at") {
    const at = Date.parse(t.at);
    if (!Number.isFinite(at)) return "Choose a valid date and time.";
    if (at <= nowMs) return "That time is in the past.";
  }
  if (t.type === "every" && !/^[1-9]\d*\s+(second|minute|hour|day|week)s?$/i.test(t.every.trim()))
    return "Interval must look like “30 minutes” or “1 hour”.";
  if (t.type === "cron" && t.cron.trim().split(/\s+/).length < 5)
    return "Cron needs at least 5 fields, e.g. “0 8 * * 1-5”.";
  const a = input.action;
  if (a.type === "prompt") {
    if (!a.prompt.trim()) return "Write the prompt to send.";
    if (!a.to?.session && !a.to?.subagent) return "Choose a target session or a subagent.";
    if (a.to?.subagent && !input.sessionID) return "A subagent schedule needs an owner session.";
  }
  if (a.type === "shell") {
    if (!a.command.trim()) return "Write the shell command.";
    if (!input.sessionID) return "A shell schedule needs an owner session to approve the command.";
  }
  if (a.type === "code") {
    if (!a.code.trim()) return "Write the Code Mode program.";
    if (!input.sessionID) return "A code schedule needs an owner session to approve its tools.";
  }
  if (input.expires && !Number.isFinite(Date.parse(input.expires))) return "Expiry is not a valid date.";
  return null;
}

export function triggerLabel(trigger: SchedulerTrigger): string {
  switch (trigger.type) {
    case "at": return `Once at ${trigger.at}`;
    case "every": return `Every ${trigger.every}`;
    case "cron": return `Cron ${trigger.cron}`;
    case "event": return `On ${trigger.server ?? "MCP"} ${trigger.event ?? "event"}`;
  }
}

export function actionLabel(action: SchedulerAction): string {
  switch (action.type) {
    case "prompt": return action.to?.subagent ? `Prompt subagent ${action.to.subagent}` : "Prompt session";
    case "shell": return `Shell: ${action.command}`;
    case "code": return "Code Mode program";
  }
}

/** Absolute time in the automation's own zone, e.g. "Thu 25 Dec 2026, 08:00 Europe/Paris". */
export function formatInZone(ms: number | undefined, tz: string): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  try {
    return `${new Intl.DateTimeFormat(undefined, {
      timeZone: tz, weekday: "short", day: "numeric", month: "short", year: "numeric",
      hour: "2-digit", minute: "2-digit", hour12: false,
    }).format(new Date(ms))} ${tz}`;
  } catch {
    return new Date(ms).toISOString();
  }
}


/** `YYYY-MM-DDTHH:mm` wall-clock of an instant in `tz`, for datetime-local inputs. */
export function wallClockInZone(ms: number | undefined, tz: string): string {
  if (!ms || !Number.isFinite(ms)) return "";
  try {
    const parts = Object.fromEntries(new Intl.DateTimeFormat("en-CA", {
      timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", hourCycle: "h23",
    }).formatToParts(new Date(ms)).map((part) => [part.type, part.value]));
    return `${parts.year}-${parts.month}-${parts.day}T${parts.hour}:${parts.minute}`;
  } catch { return ""; }
}

/** Instant (ms) of a `YYYY-MM-DDTHH:mm` wall-clock time interpreted in `tz`. */
export function instantFromWallClock(value: string, tz: string): number {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(value);
  if (!match) return Number.NaN;
  const wanted = Date.UTC(+match[1], +match[2] - 1, +match[3], +match[4], +match[5]);
  let guess = wanted;
  for (let i = 0; i < 3; i++) {
    const shown = wallClockInZone(guess, tz);
    const shownMs = Date.parse(`${shown}:00Z`);
    if (!Number.isFinite(shownMs)) return Number.NaN;
    const next = guess + (wanted - shownMs);
    if (next === guess) break;
    guess = next;
  }
  // Nonexistent wall times (DST spring-forward gap) must not silently shift.
  return wallClockInZone(guess, tz) === value.slice(0, 16) ? guess : Number.NaN;
}

export function relativeFuture(ms: number | undefined, nowMs = Date.now()): string {
  if (!ms) return "";
  const diff = ms - nowMs;
  if (diff <= 0) return "due now";
  const minutes = Math.round(diff / 60_000);
  if (minutes < 60) return `in ${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `in ${hours}h`;
  return `in ${Math.round(hours / 24)}d`;
}

export function sortAutomations(rows: SchedulerAutomation[]): SchedulerAutomation[] {
  const rank = (r: SchedulerAutomation) => (r.status === "active" ? 0 : r.status === "paused" ? 1 : 2);
  return [...rows].sort((a, b) =>
    rank(a) - rank(b) ||
    (a.nextDueAt ?? Number.MAX_SAFE_INTEGER) - (b.nextDueAt ?? Number.MAX_SAFE_INTEGER) ||
    a.name.localeCompare(b.name));
}

export const CRON_PRESETS = [
  { label: "Daily 08:00", cron: "0 8 * * *" },
  { label: "Weekdays 08:00", cron: "0 8 * * 1-5" },
  { label: "Hourly", cron: "0 * * * *" },
  { label: "Weekly Mon 09:00", cron: "0 9 * * 1" },
] as const;

export function timeZones(): string[] {
  const supported = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] })
    .supportedValuesOf?.("timeZone") ?? [];
  const local = Intl.DateTimeFormat().resolvedOptions().timeZone;
  return [...new Set([local, "Europe/Paris", "UTC", ...supported])].filter(Boolean);
}
