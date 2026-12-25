/**
 * Session → Markdown export (OpenCode GUI ideas #9), plus the message-text
 * extraction the completion-notification preview (#6) reuses.
 *
 * The generator is pure: same session + messages + export date in, same
 * Markdown out, so it is unit-testable without a server or a DOM. The
 * output is Obsidian-friendly — YAML frontmatter (`title`, `date`,
 * `session_id`, `model` when known, `tags: [rally]`), one `##` section per
 * message, reasoning in a foldable callout, tool calls summarized to
 * name + status (+ a one-line summary), and attachments listed by
 * name + mime. Attachment bytes are never embedded: a base64 image would
 * bloat the note and Obsidian cannot resolve rally's `media:<hash>` URIs,
 * so images are noted, not inlined. Darija/RTL text is preserved as-is.
 */
import type { MessageInfo, ModelRef, SessionInfo, StoredFileAttachment } from "./api";
import { normalizeToolPart, stripSubagentTags, toolSummary } from "./toolpart";

export interface ExportSessionInput {
  sessionId: string;
  title?: string;
  agent?: string;
  /** Session model; falls back to the last assistant message's model. */
  model?: string | ModelRef | null;
  messages: readonly MessageInfo[];
  /** Export timestamp; injectable for tests. Defaults to now. */
  exportedAt?: Date;
}

function modelLabel(model: string | ModelRef | null | undefined): string | undefined {
  if (typeof model === "string") return model.trim() || undefined;
  if (model && typeof model.id === "string" && model.id.length > 0) {
    return model.providerID ? `${model.providerID}/${model.id}` : model.id;
  }
  return undefined;
}

/** YAML double-quoted scalar; JSON string escaping is valid YAML here. */
function yamlString(value: string): string {
  return JSON.stringify(value);
}

function isoDate(date: Date): string {
  return date.toISOString().slice(0, 10);
}

/**
 * Filesystem/Obsidian-safe slug from a session title. Unicode letters are
 * kept (a Darija title stays readable in the vault); everything else
 * collapses to single dashes.
 */
export function exportSlug(title: string | undefined): string {
  const slug = (title ?? "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60)
    .replace(/-+$/g, "");
  return slug || "rally-session";
}

/** `<title-slug>-<YYYY-MM-DD>.md` */
export function exportFilename(title: string | undefined, exportedAt: Date = new Date()): string {
  return `${exportSlug(title)}-${isoDate(exportedAt)}.md`;
}

function attachmentLine(file: StoredFileAttachment, index: number): string {
  const name = file.name?.trim() || `attachment-${index + 1}`;
  const mime = file.mime?.trim();
  const image = mime?.startsWith("image/") ? ", image — not embedded" : "";
  return `- \`${name}\`${mime ? ` (${mime}${image})` : image ? ` (${image.slice(2)})` : ""}`;
}

/** File part (`{type:"file", …}` or nested `{file:{…}}`) as an attachment. */
function filePartAttachment(part: Record<string, unknown>): StoredFileAttachment {
  const nested =
    part.file !== null && typeof part.file === "object"
      ? (part.file as Record<string, unknown>)
      : part;
  const str = (...values: unknown[]): string | undefined =>
    values.find((value): value is string => typeof value === "string" && value.length > 0);
  return {
    mime: str(nested.mime, nested.mediaType, nested.contentType),
    name: str(nested.name, nested.filename),
  };
}

function truncateLine(text: string, max: number): string {
  const flat = text.replace(/\s+/g, " ").trim();
  const points = Array.from(flat);
  return points.length <= max ? flat : `${points.slice(0, max - 1).join("")}…`;
}

function roleHeading(message: MessageInfo): string {
  switch (message.type) {
    case "user":
      return "User";
    case "assistant":
      return "Assistant";
    case "synthetic":
      return "Subagent result";
    default:
      return message.type ? message.type[0]!.toUpperCase() + message.type.slice(1) : "Message";
  }
}

/** Markdown blocks for one message, in stream order. Empty when nothing renders. */
function messageBlocks(message: MessageInfo): string[] {
  const blocks: string[] = [];
  const parts = message.content ?? [];
  const hasTextPart = parts.some((part) => part.type === "text" && part.text);

  if (message.type === "synthetic") {
    const body = stripSubagentTags(messagePlainText(message));
    if (body) blocks.push(body);
  } else if (parts.length === 0 || !hasTextPart) {
    // User messages (and older assistant payloads) carry plain `text`.
    if (typeof message.text === "string" && message.text.trim().length > 0) {
      blocks.push(message.text.trim());
    }
  }

  let fileIndex = 0;
  for (const part of parts) {
    if (part.type === "text" && part.text?.trim()) {
      if (message.type !== "synthetic") blocks.push(part.text.trim());
    } else if (part.type === "reasoning" && part.text?.trim()) {
      const quoted = part.text
        .trim()
        .split("\n")
        .map((line) => `> ${line}`)
        .join("\n");
      blocks.push(`> [!note]- Thinking\n${quoted}`);
    } else if (part.type === "tool") {
      const tool = normalizeToolPart(part);
      if (!tool) continue;
      const summary = truncateLine(toolSummary(tool), 160);
      const error = tool.error ? ` — ${truncateLine(tool.error.message, 160)}` : "";
      blocks.push(
        `- 🔧 **${tool.label}** (\`${tool.name}\`) — ${tool.status}` +
          `${summary ? `: ${summary}` : ""}${error}`,
      );
    } else if (part.type === "file") {
      blocks.push(attachmentLine(filePartAttachment(part as Record<string, unknown>), fileIndex));
      fileIndex += 1;
    }
  }

  const files = message.files ?? [];
  if (files.length > 0) {
    blocks.push(
      ["**Attachments:**", ...files.map((file, index) => attachmentLine(file, index))].join("\n"),
    );
  }
  return blocks;
}

/** Generate the full Markdown document for a session. */
export function sessionToMarkdown(input: ExportSessionInput): string {
  const exportedAt = input.exportedAt ?? new Date();
  const title = input.title?.trim() || "Untitled thread";
  const model =
    modelLabel(input.model) ??
    [...input.messages].reverse().map((message) => modelLabel(message.model)).find(Boolean);

  const frontmatter = [
    "---",
    `title: ${yamlString(title)}`,
    `date: ${isoDate(exportedAt)}`,
    `session_id: ${yamlString(input.sessionId)}`,
    ...(model ? [`model: ${yamlString(model)}`] : []),
    ...(input.agent?.trim() ? [`agent: ${yamlString(input.agent.trim())}`] : []),
    "tags: [rally]",
    "---",
  ].join("\n");

  const sections: string[] = [`# ${title}`];
  for (const message of input.messages) {
    const blocks = messageBlocks(message);
    if (blocks.length === 0) continue;
    const created = message.time?.created;
    const stamp =
      typeof created === "number" && Number.isFinite(created)
        ? `\n\n*${new Date(created).toISOString().slice(0, 16).replace("T", " ")} UTC*`
        : "";
    sections.push(`## ${roleHeading(message)}${stamp}\n\n${blocks.join("\n\n")}`);
  }

  return `${frontmatter}\n\n${sections.join("\n\n")}\n`;
}

/** Convenience wrapper for a fetched session (title/agent/model from it). */
export function sessionInfoToMarkdown(
  session: SessionInfo | null,
  sessionId: string,
  messages: readonly MessageInfo[],
  exportedAt?: Date,
): string {
  return sessionToMarkdown({
    sessionId,
    title: session?.title,
    agent: session?.agent,
    model: session?.model,
    messages,
    exportedAt,
  });
}

/**
 * Save text as a downloaded file via a blob URL. This is the save
 * mechanism for export: the dialog plugin is registered with only the
 * `dialog:allow-open` capability and there is no fs plugin, so a native
 * save dialog could neither open nor write — the webview download is the
 * route that works without new plugin dependencies/capabilities.
 */
export function downloadTextFile(filename: string, text: string): void {
  const blob = new Blob([text], { type: "text/markdown;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// ---------------------------------------------------------------------------
// Notification reply preview (#6): plain text of the latest assistant reply.
// ---------------------------------------------------------------------------

/** Plain text of a message: top-level `text`, else its text parts joined. */
export function messagePlainText(message: MessageInfo): string {
  if (typeof message.text === "string" && message.text.trim().length > 0) return message.text;
  return (message.content ?? [])
    .filter((part) => part.type === "text" && typeof part.text === "string")
    .map((part) => part.text ?? "")
    .join("\n");
}

/** Light markdown stripping so a preview reads as prose, not syntax. */
function previewText(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/^[#>\s]+/gm, "")
    .replace(/[*_`~]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * First ~`max` characters of the latest assistant reply, markdown stripped
 * and whitespace collapsed, RTL text preserved. Undefined when the session
 * has no assistant text yet (e.g. the turn only ran tools).
 */
export function lastAssistantPreview(
  messages: readonly MessageInfo[],
  max = 120,
): string | undefined {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index]!;
    if (message.type !== "assistant") continue;
    const text = previewText(messagePlainText(message));
    if (text.length === 0) continue;
    const points = Array.from(text);
    return points.length <= max ? text : `${points.slice(0, max - 1).join("")}…`;
  }
  return undefined;
}
