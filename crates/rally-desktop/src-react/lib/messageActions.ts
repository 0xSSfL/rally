/**
 * Pure helpers for the user-message hover actions (edit / share / copy).
 *
 * Edit is fork-and-send, never an in-place rewrite: the edited prompt runs
 * in a fork copied up to *before* the original message, so this thread is
 * unchanged (same semantics as the Changes pane's "Edit prompt & fork").
 *
 * Share has no public-link backend, so it never invents one: it offers the
 * message text itself (clipboard), a Markdown download of the single
 * message, or the platform share sheet where one exists. Everything here
 * is pure so it is unit-testable without a DOM or a server.
 */

/** Trimmed edited prompt, or null when there is nothing to send. */
export function validateEditedPrompt(draft: string): string | null {
  const value = draft.trim();
  return value.length > 0 ? value : null;
}

/**
 * Filesystem-safe slug from message text. Unicode letters are kept (a
 * Darija message stays readable); everything else collapses to dashes.
 */
export function messageSlug(text: string): string {
  const slug = text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/g, "");
  return slug || "message";
}

/** `rally-message-<slug>-<YYYY-MM-DD>.md` */
export function messageShareFilename(text: string, exportedAt: Date = new Date()): string {
  return `rally-message-${messageSlug(text)}-${exportedAt.toISOString().slice(0, 10)}.md`;
}

export interface MessageShareInput {
  text: string;
  /** Message creation time (ms epoch), when known. */
  createdMs?: number;
  /** Attachment display names; bytes are never embedded. */
  fileNames?: readonly string[];
}

/** Markdown document for one shared/downloaded user message. */
export function messageToMarkdown(input: MessageShareInput): string {
  const blocks = ["# Message"];
  if (typeof input.createdMs === "number" && Number.isFinite(input.createdMs)) {
    blocks.push(`*${new Date(input.createdMs).toISOString().slice(0, 16).replace("T", " ")} UTC*`);
  }
  const text = input.text.trim();
  if (text.length > 0) blocks.push(text);
  const files = (input.fileNames ?? []).map((name) => name.trim()).filter(Boolean);
  if (files.length > 0) {
    blocks.push(
      ["**Attachments (not included):**", ...files.map((name) => `- \`${name}\``)].join("\n"),
    );
  }
  return `${blocks.join("\n\n")}\n`;
}

/** Payload for `navigator.share` — the message itself, never a fake link. */
export function messageSharePayload(text: string): { title: string; text: string } {
  return { title: "Rally message", text };
}

/** True when a native-share rejection is just the user dismissing the sheet. */
export function isShareAbort(cause: unknown): boolean {
  return (
    cause !== null &&
    typeof cause === "object" &&
    "name" in cause &&
    (cause as { name?: unknown }).name === "AbortError"
  );
}

/** Human-readable message for an unknown thrown value. */
export function actionErrorMessage(cause: unknown): string {
  if (cause instanceof Error && cause.message.trim().length > 0) return cause.message;
  if (typeof cause === "string" && cause.trim().length > 0) return cause;
  return "Something went wrong. Please try again.";
}
