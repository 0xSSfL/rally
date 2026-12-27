import { describe, expect, it } from "vitest";

import type { MessageInfo } from "./api";
import {
  exportFilename,
  exportSlug,
  lastAssistantPreview,
  sessionToMarkdown,
} from "./exportSession";

const EXPORTED = new Date("2026-12-23T15:51:00Z");

function message(partial: Partial<MessageInfo> & { type: string }): MessageInfo {
  return { id: `m-${Math.random()}`, ...partial };
}

describe("sessionToMarkdown frontmatter", () => {
  it("emits Obsidian YAML with title, date, session id, model and rally tag", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_123",
      title: 'Fix "export": now',
      model: { id: "gpt-x", providerID: "openai" },
      agent: "build",
      messages: [],
      exportedAt: EXPORTED,
    });
    expect(md.startsWith("---\n")).toBe(true);
    expect(md).toContain('title: "Fix \\"export\\": now"');
    expect(md).toContain("date: 2026-12-23");
    expect(md).toContain('session_id: "ses_123"');
    expect(md).toContain('model: "openai/gpt-x"');
    expect(md).toContain('agent: "build"');
    expect(md).toContain("tags: [rally]");
    expect(md).toContain('# Fix "export": now');
  });

  it("omits model when unknown and falls back to the last assistant model", () => {
    const unknown = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [message({ type: "user", text: "hi" })],
      exportedAt: EXPORTED,
    });
    expect(unknown).not.toContain("model:");
    expect(unknown).toContain("# Untitled thread");

    const fromMessage = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [
        message({ type: "assistant", text: "done", model: { id: "m1", providerID: "p1" } }),
      ],
      exportedAt: EXPORTED,
    });
    expect(fromMessage).toContain('model: "p1/m1"');
  });
});

describe("sessionToMarkdown body", () => {
  it("renders user/assistant sections in order and preserves Darija RTL text", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_1",
      title: "Darija",
      messages: [
        message({ type: "user", text: "سلام، كيفاش نصلح هاد المشكل؟" }),
        message({
          type: "assistant",
          content: [{ type: "text", text: "أول حاجة، شوف **اللوغ** ديال السيرفر." }],
        }),
      ],
      exportedAt: EXPORTED,
    });
    expect(md).toContain("## User\n\nسلام، كيفاش نصلح هاد المشكل؟");
    expect(md).toContain("## Assistant\n\nأول حاجة، شوف **اللوغ** ديال السيرفر.");
    expect(md.indexOf("## User")).toBeLessThan(md.indexOf("## Assistant"));
  });

  it("summarizes tool calls by name + status without raw input/output dumps", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [
        message({
          type: "assistant",
          content: [
            {
              type: "tool",
              id: "call_1",
              name: "grep",
              state: {
                status: "completed",
                input: { pattern: "exportSession", path: "src-react" },
                content: [{ type: "text", text: "RAW OUTPUT THAT MUST NOT APPEAR" }],
              },
            },
            {
              type: "tool",
              id: "call_2",
              name: "shell",
              state: {
                status: "error",
                input: { command: "false" },
                error: { message: "exit 1" },
              },
            },
            { type: "text", text: "Found it." },
          ],
        }),
      ],
      exportedAt: EXPORTED,
    });
    expect(md).toContain("- 🔧 **Searched files** (`grep`) — completed: exportSession in src-react");
    expect(md).toContain("- 🔧 **Ran command** (`shell`) — error: false — exit 1");
    expect(md).not.toContain("RAW OUTPUT");
    expect(md).toContain("Found it.");
  });

  it("lists attachments by name + mime and never embeds base64", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [
        message({
          type: "user",
          text: "look at this",
          files: [
            { name: "screenshot.png", mime: "image/png", data: "aGVsbG8td29ybGQ=" },
            { name: "notes.pdf", mime: "application/pdf", uri: "media:abc123" },
            { mime: "text/plain" },
          ],
        }),
        message({
          type: "assistant",
          content: [
            { type: "file", name: "chart.jpg", mime: "image/jpeg", data: "aGVsbG8=" },
            { type: "text", text: "Here is the chart." },
          ],
        }),
      ],
      exportedAt: EXPORTED,
    });
    expect(md).toContain("**Attachments:**");
    expect(md).toContain("- `screenshot.png` (image/png, image — not embedded)");
    expect(md).toContain("- `notes.pdf` (application/pdf)");
    expect(md).toContain("- `attachment-3` (text/plain)");
    expect(md).toContain("- `chart.jpg` (image/jpeg, image — not embedded)");
    expect(md).not.toContain("aGVsbG8");
    expect(md).not.toContain("media:abc123");
    expect(md).not.toContain("data:image");
  });

  it("folds reasoning into a callout and strips subagent wrapper tags", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [
        message({
          type: "assistant",
          content: [
            { type: "reasoning", text: "check the logs\nthen decide" },
            { type: "text", text: "Decided." },
          ],
        }),
        message({
          type: "synthetic",
          text: '<subagent agent="explore" state="completed">All clear.</subagent>',
        }),
      ],
      exportedAt: EXPORTED,
    });
    expect(md).toContain("> [!note]- Thinking\n> check the logs\n> then decide");
    expect(md).toContain("## Subagent result\n\nAll clear.");
    expect(md).not.toContain("<subagent");
  });

  it("skips empty messages", () => {
    const md = sessionToMarkdown({
      sessionId: "ses_1",
      messages: [message({ type: "assistant", content: [] }), message({ type: "user", text: "hi" })],
      exportedAt: EXPORTED,
    });
    expect(md).not.toContain("## Assistant");
    expect(md).toContain("## User");
  });
});

describe("exportFilename", () => {
  it("slugs the title and appends the date", () => {
    expect(exportFilename("Fix the Export Button!", EXPORTED)).toBe(
      "fix-the-export-button-2026-12-23.md",
    );
    expect(exportFilename(undefined, EXPORTED)).toBe("rally-session-2026-12-23.md");
    expect(exportFilename("!!!", EXPORTED)).toBe("rally-session-2026-12-23.md");
  });

  it("keeps Darija letters readable in the slug", () => {
    expect(exportSlug("إصلاح التصدير")).toBe("إصلاح-التصدير");
  });
});

describe("lastAssistantPreview", () => {
  it("returns the latest assistant text, markdown stripped, RTL preserved", () => {
    const preview = lastAssistantPreview([
      message({ type: "user", text: "شنو وقع؟" }),
      message({ type: "assistant", text: "old reply" }),
      message({
        type: "assistant",
        content: [{ type: "text", text: "## صافي\n\nتصلح **المشكل**، شوف [اللوغ](http://x)." }],
      }),
    ]);
    expect(preview).toBe("صافي تصلح المشكل، شوف اللوغ.");
  });

  it("truncates to ~120 characters with an ellipsis", () => {
    const preview = lastAssistantPreview([
      message({ type: "assistant", text: "a".repeat(300) }),
    ]);
    expect(preview).toHaveLength(120);
    expect(preview?.endsWith("…")).toBe(true);
  });

  it("is undefined when no assistant text exists", () => {
    expect(lastAssistantPreview([message({ type: "user", text: "hi" })])).toBeUndefined();
    expect(
      lastAssistantPreview([
        message({
          type: "assistant",
          content: [{ type: "tool", name: "grep", state: { status: "completed" } }],
        }),
      ]),
    ).toBeUndefined();
  });
});
