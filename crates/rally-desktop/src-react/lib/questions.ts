/**
 * Structured agent questions (the server's form service).
 *
 * The agent's `question` tool — and MCP elicitations — park a form on the
 * session (`GET /api/session/{id}/form`) and block until it is answered
 * (`POST …/form/{formID}/reply`) or dismissed (`DELETE …/form/{formID}`).
 * The GUI previously never rendered these, so a question either timed out
 * or was answered from another client; the permission card was only half
 * of "needs you".
 *
 * Secret fields (`secret: true`, set by the question tool for
 * passwords/tokens) are masked while typing and are never written to
 * localStorage, drafts or logs by this client. The server redacts them
 * from the `form.replied` event, from form state reads and from the
 * persisted tool output, so the value exists only in the reply request
 * and in server memory until the waiter consumes it — the agent receives
 * a redacted placeholder, which the card states plainly.
 */
import { api } from "./api";

export interface QuestionOption {
  value: string;
  label: string;
  description?: string;
}

export interface QuestionField {
  key: string;
  /** Short header (the question tool's `header`). */
  title?: string;
  /** The full question text. */
  description?: string;
  type: string;
  required: boolean;
  options: QuestionOption[];
  /** A free-text "type your own answer" is allowed alongside options. */
  custom: boolean;
  secret: boolean;
  placeholder?: string;
}

export interface PendingQuestion {
  id: string;
  sessionId: string;
  title: string;
  fields: QuestionField[];
  /** `metadata.kind` — `question` for the agent tool, others for MCP. */
  kind?: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function str(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/**
 * A field is secret only when the server says so explicitly
 * (`secret: true`, or a `password` format from a future schema). No
 * title heuristics: guessing wrong either leaks a real secret into a
 * plain input or masks an ordinary answer for no reason.
 */
export function isSecretField(raw: Record<string, unknown>): boolean {
  return raw.secret === true || raw.format === "password";
}

/** Normalize one raw form field; null for shapes the card cannot render. */
export function normalizeField(raw: unknown): QuestionField | null {
  if (!isRecord(raw)) return null;
  const key = str(raw.key);
  const type = str(raw.type);
  if (!key || !type) return null;
  // External fields are an acknowledgement link, not a question; the card
  // does not render them (and must not auto-acknowledge on the user's
  // behalf), so a form containing one is left to other clients.
  if (type === "external") return null;
  const options: QuestionOption[] = [];
  if (Array.isArray(raw.options)) {
    for (const entry of raw.options) {
      if (!isRecord(entry)) continue;
      const value = str(entry.value) ?? str(entry.label);
      if (!value) continue;
      options.push({
        value,
        label: str(entry.label) ?? value,
        description: str(entry.description),
      });
    }
  }
  const secret = isSecretField(raw);
  return {
    key,
    title: str(raw.title),
    description: str(raw.description),
    type,
    required: raw.required === true,
    // A secret is typed, never picked from a list of candidates.
    options: secret ? [] : options,
    custom: raw.custom === true || options.length === 0,
    secret,
    placeholder: str(raw.placeholder),
  };
}

/** Normalize one raw form; null when it has no renderable fields. */
export function normalizeQuestion(raw: unknown): PendingQuestion | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  const sessionId = str(raw.sessionID);
  if (!id || !sessionId || !Array.isArray(raw.fields)) return null;
  const fields: QuestionField[] = [];
  for (const entry of raw.fields) {
    const field = normalizeField(entry);
    if (!field) return null; // one unrenderable field → leave the whole form alone
    fields.push(field);
  }
  if (fields.length === 0) return null;
  return {
    id,
    sessionId,
    title: str(raw.title) ?? "Question",
    fields,
    kind: isRecord(raw.metadata) ? str(raw.metadata.kind) : undefined,
  };
}

export function normalizeQuestions(raw: unknown): PendingQuestion[] {
  if (!Array.isArray(raw)) return [];
  const out: PendingQuestion[] = [];
  for (const entry of raw) {
    const question = normalizeQuestion(entry);
    if (question) out.push(question);
  }
  return out;
}

// ---------------------------------------------------------------------------
// Answer building (pure)
// ---------------------------------------------------------------------------

/** What the card holds per field before submit. */
export interface FieldValue {
  /** Selected option values (single-select keeps at most one). */
  selected: string[];
  /** Free-text answer; when non-empty it wins over the selection. */
  custom: string;
}

export const emptyFieldValue = (): FieldValue => ({ selected: [], custom: "" });

export type BuildAnswerResult =
  | { ok: true; answer: Record<string, string | string[]> }
  | { ok: false; missing: string[] };

/**
 * Build the reply payload from card state. Multiselect fields answer with
 * an array (custom text appended as one entry); everything else answers
 * with a string. Required fields with no selection and no custom text are
 * reported missing instead of sending an answer the server would reject.
 * Secret values pass through untouched here — redaction is the server's
 * job, and this function must never log or store what it was given.
 */
export function buildAnswer(
  fields: readonly QuestionField[],
  values: Readonly<Record<string, FieldValue>>,
): BuildAnswerResult {
  const answer: Record<string, string | string[]> = {};
  const missing: string[] = [];
  for (const field of fields) {
    const value = values[field.key] ?? emptyFieldValue();
    const custom = value.custom.trim();
    if (field.type === "multiselect") {
      const picked = [...value.selected];
      if (custom.length > 0 && !picked.includes(custom)) picked.push(custom);
      if (picked.length === 0) {
        if (field.required) missing.push(field.key);
        continue;
      }
      answer[field.key] = picked;
      continue;
    }
    const single = custom.length > 0 ? custom : value.selected[0];
    if (single === undefined || single.length === 0) {
      if (field.required) missing.push(field.key);
      continue;
    }
    answer[field.key] = single;
  }
  return missing.length > 0 ? { ok: false, missing } : { ok: true, answer };
}

/** True when the form asks for at least one secret. */
export function hasSecretField(question: PendingQuestion): boolean {
  return question.fields.some((field) => field.secret);
}

// ---------------------------------------------------------------------------
// Server calls
// ---------------------------------------------------------------------------

/** `GET /api/session/{id}/form` — pending questions for the session. */
export async function listSessionQuestions(
  sessionId: string,
  signal?: AbortSignal,
): Promise<PendingQuestion[]> {
  const rows = await api<unknown>(`/session/${encodeURIComponent(sessionId)}/form`, { signal });
  return normalizeQuestions(rows);
}

/**
 * Count of pending question forms in this location (`GET /api/form`, the
 * global pending-form list; the server only lists `pending` forms).
 * Fail-closed: throws on transport failure, HTTP error, or a malformed
 * payload, so a caller gating on "nothing is waiting on the user" (the
 * dormant sweep) never mistakes a failed check for zero. Counts raw rows,
 * including forms the card cannot render (external fields) — those still
 * block work.
 */
export async function pendingQuestionCount(): Promise<number> {
  const rows = await api<unknown>("/form");
  if (!Array.isArray(rows)) {
    throw new Error("Malformed pending-form list response");
  }
  return rows.length;
}

/** `POST /api/session/{id}/form/{formID}/reply` with `{answer}`. */
export async function replyToQuestion(
  sessionId: string,
  formId: string,
  answer: Record<string, string | string[]>,
): Promise<void> {
  await api<void>(
    `/session/${encodeURIComponent(sessionId)}/form/${encodeURIComponent(formId)}/reply`,
    { method: "POST", body: { answer } },
  );
}

/** `DELETE /api/session/{id}/form/{formID}` — dismiss without answering. */
export async function dismissQuestion(sessionId: string, formId: string): Promise<void> {
  await api<void>(`/session/${encodeURIComponent(sessionId)}/form/${encodeURIComponent(formId)}`, {
    method: "DELETE",
  });
}
