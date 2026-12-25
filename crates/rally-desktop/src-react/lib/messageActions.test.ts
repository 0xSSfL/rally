import { describe, expect, it } from "vitest";

import {
  actionErrorMessage,
  isShareAbort,
  messageShareFilename,
  messageSharePayload,
  messageSlug,
  messageToMarkdown,
  validateEditedPrompt,
} from "./messageActions";

describe("validateEditedPrompt", () => {
  it("trims the ends and keeps inner newlines", () => {
    expect(validateEditedPrompt("  fix this\nplease  ")).toBe("fix this\nplease");
  });

  it("rejects empty and whitespace-only drafts", () => {
    expect(validateEditedPrompt("")).toBeNull();
    expect(validateEditedPrompt(" \n\t ")).toBeNull();
  });
});

describe("messageSlug / messageShareFilename", () => {
  it("slugs punctuation away and dates the file", () => {
    expect(messageSlug("Fix the login bug! (urgent)")).toBe("fix-the-login-bug-urgent");
    expect(messageShareFilename("Fix the login bug!", new Date("2026-12-24T09:00:00Z"))).toBe(
      "rally-message-fix-the-login-bug-2026-12-24.md",
    );
  });

  it("keeps Darija letters and falls back for symbol-only text", () => {
    expect(messageSlug("صلح هاد المشكل")).toBe("صلح-هاد-المشكل");
    expect(messageSlug("!!! ???")).toBe("message");
    expect(messageSlug("")).toBe("message");
  });

  it("caps the slug length without a trailing dash", () => {
    const slug = messageSlug("word ".repeat(30));
    expect(slug.length).toBeLessThanOrEqual(40);
    expect(slug.endsWith("-")).toBe(false);
  });
});

describe("messageToMarkdown", () => {
  it("renders the message with its date and attachment names", () => {
    const md = messageToMarkdown({
      text: "  Please review this screenshot. ",
      createdMs: Date.UTC(2026, 11, 24, 9, 8),
      fileNames: ["shot.png", "  "],
    });
    expect(md).toContain("# Message");
    expect(md).toContain("*2026-12-24 09:08 UTC*");
    expect(md).toContain("Please review this screenshot.");
    expect(md).toContain("**Attachments (not included):**");
    expect(md).toContain("- `shot.png`");
    expect(md.endsWith("\n")).toBe(true);
  });

  it("omits date and attachments when unknown, and never invents a link", () => {
    const md = messageToMarkdown({ text: "hello" });
    expect(md).toBe("# Message\n\nhello\n");
    expect(md).not.toContain("http");
  });
});

describe("share payload / abort / errors", () => {
  it("shares the text itself, with no url field", () => {
    const payload = messageSharePayload("hello");
    expect(payload).toEqual({ title: "Rally message", text: "hello" });
    expect(payload).not.toHaveProperty("url");
  });

  it("recognises a dismissed native share sheet", () => {
    expect(isShareAbort({ name: "AbortError" })).toBe(true);
    expect(isShareAbort(new Error("nope"))).toBe(false);
    expect(isShareAbort(null)).toBe(false);
    expect(isShareAbort("AbortError")).toBe(false);
  });

  it("formats unknown errors without swallowing real messages", () => {
    expect(actionErrorMessage(new Error("fork failed"))).toBe("fork failed");
    expect(actionErrorMessage("plain failure")).toBe("plain failure");
    expect(actionErrorMessage(undefined)).toContain("Something went wrong");
    expect(actionErrorMessage(new Error("  "))).toContain("Something went wrong");
  });
});
