import { afterEach, describe, expect, it, vi } from "vitest";

import {
  attachmentToPromptFile,
  classifyAttachment,
  clipboardFiles,
  fileToAttachment,
  fileUriFor,
  formatAttachmentSize,
  isUnsupportedImageFile,
  MAX_ATTACHMENT_BYTES,
  pasteNeedsNativeImage,
  storedFileImageSrc,
  uriListAttachments,
  validateAttachment,
  type ComposerAttachment,
} from "./attachments";
import {
  PASTE_ATTACHMENT_BYTES,
  PASTE_ATTACHMENT_LINES,
  shouldAttachPastedText,
} from "./pastedText";

function attachment(partial: Partial<ComposerAttachment>): ComposerAttachment {
  return {
    id: "a1",
    name: "file.png",
    mime: "image/png",
    size: 10,
    kind: "image",
    ...partial,
  };
}

describe("classifyAttachment", () => {
  it("accepts the image types providers take", () => {
    expect(classifyAttachment("a.png", "image/png")).toBe("image");
    expect(classifyAttachment("a.jpg", "image/jpeg")).toBe("image");
    expect(classifyAttachment("a.gif", "image/gif")).toBe("image");
    expect(classifyAttachment("a.webp", "image/webp")).toBe("image");
  });

  it("rejects image types the server drops", () => {
    expect(classifyAttachment("a.bmp", "image/bmp")).toBe("unsupported");
    expect(classifyAttachment("a.heic", "image/heic")).toBe("unsupported");
    expect(classifyAttachment("a.avif", "image/avif")).toBe("unsupported");
    expect(classifyAttachment("a.svg", "image/svg+xml")).toBe("unsupported");
  });

  it("classifies PDFs and text by MIME and by extension", () => {
    expect(classifyAttachment("doc.pdf", "application/pdf")).toBe("pdf");
    expect(classifyAttachment("notes.md", "text/markdown")).toBe("text");
    expect(classifyAttachment("notes.md", "")).toBe("text");
    expect(classifyAttachment("data.json", "application/json")).toBe("text");
    expect(classifyAttachment("main.rs", "")).toBe("text");
    expect(classifyAttachment("app.tsx", "application/octet-stream")).toBe("text");
    expect(classifyAttachment("plain", "text/plain; charset=utf-8")).toBe("text");
  });

  it("falls back to the extension when no MIME was reported", () => {
    expect(classifyAttachment("photo.png", "")).toBe("image");
    expect(classifyAttachment("doc.pdf", "")).toBe("pdf");
  });

  it("accepts audio by MIME and by extension", () => {
    expect(classifyAttachment("song.mp3", "audio/mpeg")).toBe("audio");
    expect(classifyAttachment("voice.wav", "audio/wav")).toBe("audio");
    expect(classifyAttachment("voice.wav", "audio/x-wav")).toBe("audio");
    expect(classifyAttachment("note.ogg", "audio/ogg")).toBe("audio");
    expect(classifyAttachment("track.flac", "audio/flac")).toBe("audio");
    expect(classifyAttachment("memo.m4a", "audio/mp4")).toBe("audio");
    expect(classifyAttachment("memo.m4a", "")).toBe("audio");
    expect(classifyAttachment("song.mp3", "application/octet-stream")).toBe("audio");
    expect(validateAttachment("Shobee - Break Your Face.mp3", "audio/mpeg", 1024)).toBeNull();
  });

  it("rejects everything else", () => {
    expect(classifyAttachment("archive.zip", "application/zip")).toBe("unsupported");
    expect(classifyAttachment("movie.mp4", "video/mp4")).toBe("unsupported");
    expect(classifyAttachment("binary", "application/octet-stream")).toBe("unsupported");
    expect(classifyAttachment("binary", "")).toBe("unsupported");
  });
});

describe("validateAttachment", () => {
  it("accepts a small supported file", () => {
    expect(validateAttachment("a.png", "image/png", 1024)).toBeNull();
    expect(validateAttachment("a.png", "image/png", MAX_ATTACHMENT_BYTES)).toBeNull();
  });

  it("refuses oversize files with both sizes named", () => {
    const error = validateAttachment("big.png", "image/png", MAX_ATTACHMENT_BYTES + 1);
    expect(error).toContain("big.png");
    expect(error).toContain("20 MB");
  });

  it("refuses unsupported types", () => {
    expect(validateAttachment("a.zip", "application/zip", 10)).toContain("not a supported");
    expect(validateAttachment("a.heic", "image/heic", 10)).toContain("not a supported");
  });
});

describe("fileUriFor", () => {
  it("joins directory and relative path into a file URI", () => {
    expect(fileUriFor("/home/me/project", "src/app.ts")).toBe(
      "file:///home/me/project/src/app.ts",
    );
    expect(fileUriFor("/home/me/project/", "src/app.ts")).toBe(
      "file:///home/me/project/src/app.ts",
    );
  });

  it("percent-encodes spaces, # and other specials per segment", () => {
    expect(fileUriFor("/home/me/my project", "notes #1?.md")).toBe(
      "file:///home/me/my%20project/notes%20%231%3F.md",
    );
  });

  it("keeps the trailing slash of a directory", () => {
    expect(fileUriFor("/home/me/project", "src/components/")).toBe(
      "file:///home/me/project/src/components/",
    );
    expect(fileUriFor("/home/me/project", "")).toBe("file:///home/me/project/");
  });

  it("handles Windows drive and UNC directories", () => {
    expect(fileUriFor("C:\\Users\\me\\project", "src\\app.ts")).toBe(
      "file:///C:/Users/me/project/src/app.ts",
    );
    expect(fileUriFor("\\\\host\\share\\project", "a b.txt")).toBe(
      "file://host/share/project/a%20b.txt",
    );
  });
});

describe("attachmentToPromptFile", () => {
  it("uses the data URL and finds the token mention", () => {
    const file = attachmentToPromptFile(
      attachment({ dataUrl: "data:image/png;base64,AAA", token: "[Image 1]" }),
      "look at [Image 1] please",
    );
    expect(file).toEqual({
      uri: "data:image/png;base64,AAA",
      name: "file.png",
      mention: { start: 8, end: 17, text: "[Image 1]" },
    });
  });

  it("searches from the given offset so repeated tokens resolve in order", () => {
    const text = "[Image 1] and [Image 1]";
    const file = attachmentToPromptFile(
      attachment({ fileUri: "file:///p/a.png", token: "[Image 1]" }),
      text,
      9,
    );
    expect(file.uri).toBe("file:///p/a.png");
    expect(file.mention).toEqual({ start: 14, end: 23, text: "[Image 1]" });
  });

  it("omits the mention when the token was deleted from the text", () => {
    const file = attachmentToPromptFile(
      attachment({ dataUrl: "data:image/png;base64,AAA", token: "[Image 1]" }),
      "no token here",
    );
    expect(file.mention).toBeUndefined();
  });

  it("sends token-less attachments without a mention", () => {
    const file = attachmentToPromptFile(
      attachment({ name: "notes.md", kind: "text", fileUri: "file:///p/notes.md" }),
      "summarize notes.md",
    );
    expect(file).toEqual({ uri: "file:///p/notes.md", name: "notes.md" });
  });
});

describe("storedFileImageSrc", () => {
  it("builds a data URL from inline base64", () => {
    expect(storedFileImageSrc({ data: "AAA", mime: "image/png" })).toBe(
      "data:image/png;base64,AAA",
    );
  });

  it("resolves media: refs against the server media route", () => {
    const hash = "a".repeat(64);
    const src = storedFileImageSrc({ uri: `media:${hash}`, mime: "image/png" });
    // Bare path before the connection resolves, absolute URL afterwards.
    expect(src?.endsWith(`/api/experimental/media/${hash}`)).toBe(true);
  });

  it("passes loadable URIs through", () => {
    expect(storedFileImageSrc({ uri: "data:image/gif;base64,AAA" })).toBe(
      "data:image/gif;base64,AAA",
    );
    expect(storedFileImageSrc({ uri: "https://example.com/a.png" })).toBe(
      "https://example.com/a.png",
    );
    expect(storedFileImageSrc({ uri: "blob:https://example.com/id" })).toBe(
      "blob:https://example.com/id",
    );
  });

  it("returns null when nothing is renderable", () => {
    expect(storedFileImageSrc({})).toBeNull();
    expect(storedFileImageSrc({ mime: "image/png" })).toBeNull();
    expect(storedFileImageSrc({ data: "AAA" })).toBeNull();
    expect(storedFileImageSrc({ uri: "file:///home/me/a.png" })).toBeNull();
    expect(storedFileImageSrc({ uri: "media:" })).toBeNull();
  });
});

describe("formatAttachmentSize", () => {
  it("formats binary sizes compactly", () => {
    expect(formatAttachmentSize(0)).toBe("0 B");
    expect(formatAttachmentSize(512)).toBe("512 B");
    expect(formatAttachmentSize(1024)).toBe("1 KB");
    expect(formatAttachmentSize(1536)).toBe("1.5 KB");
    expect(formatAttachmentSize(MAX_ATTACHMENT_BYTES)).toBe("20 MB");
    expect(formatAttachmentSize(3 * 1024 * 1024 * 1024)).toBe("3 GB");
  });
});

describe("fileToAttachment", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("reads the file as a data URL and classifies it", async () => {
    // Node has File but no FileReader; stub the browser reader.
    class FakeFileReader {
      result: string | null = null;
      error: Error | null = null;
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      readAsDataURL(file: File): void {
        void file.arrayBuffer().then(
          (buffer) => {
            const binary = String.fromCharCode(...new Uint8Array(buffer));
            this.result = `data:${file.type};base64,${btoa(binary)}`;
            this.onload?.();
          },
          (cause: unknown) => {
            this.error = cause instanceof Error ? cause : new Error(String(cause));
            this.onerror?.();
          },
        );
      }
    }
    vi.stubGlobal("FileReader", FakeFileReader);

    const file = new File(["hello"], "notes.md", { type: "text/markdown" });
    const result = await fileToAttachment(file, "[PDF 1]");
    expect(result.name).toBe("notes.md");
    expect(result.mime).toBe("text/markdown");
    expect(result.size).toBe(5);
    expect(result.kind).toBe("text");
    expect(result.token).toBe("[PDF 1]");
    expect(result.dataUrl).toBe(`data:text/markdown;base64,${btoa("hello")}`);
    expect(result.id.length).toBeGreaterThan(0);
  });
});

describe("clipboardFiles", () => {
  const png = new File([new Uint8Array([137, 80, 78, 71])], "", {
    type: "image/png",
  });

  it("reads files when the engine fills clipboardData.files", () => {
    expect(clipboardFiles({ files: [png], items: [] })).toEqual([png]);
  });

  it("reads a WebKitGTK screenshot paste exposed only via items", () => {
    const files = clipboardFiles({
      files: [],
      items: [{ kind: "file", getAsFile: () => png }],
    });
    expect(files).toEqual([png]);
    expect(files[0].type).toBe("image/png");
  });

  it("does not double-attach when both files and items carry the image", () => {
    // Chromium's getAsFile() returns a FRESH File per call, so identity
    // dedupe cannot work; items must be ignored when files is populated.
    const files = clipboardFiles({
      files: [png],
      items: [
        {
          kind: "file",
          getAsFile: () =>
            new File([new Uint8Array([137, 80, 78, 71])], "", {
              type: "image/png",
            }),
        },
      ],
    });
    expect(files).toEqual([png]);
  });

  it("ignores string items and null files", () => {
    expect(
      clipboardFiles({
        files: [],
        items: [
          { kind: "string", getAsFile: () => null },
          { kind: "file", getAsFile: () => null },
          { kind: "file" },
        ],
      }),
    ).toEqual([]);
    expect(clipboardFiles({})).toEqual([]);
  });
});

describe("paste image fallbacks", () => {
  it("flags image files the composer cannot attach as-is", () => {
    expect(isUnsupportedImageFile({ name: "a.bmp", type: "image/bmp" })).toBe(true);
    expect(isUnsupportedImageFile({ name: "a.heic", type: "image/heic" })).toBe(true);
    expect(isUnsupportedImageFile({ name: "a.png", type: "image/png" })).toBe(false);
    expect(isUnsupportedImageFile({ name: "a.mp3", type: "audio/mpeg" })).toBe(false);
  });

  it("parses copied-file uri-list entries for image, PDF and audio only", () => {
    const entries = uriListAttachments(
      "# comment\r\nfile:///home/me/My%20Shot.png\r\nfile:///home/me/song.mp3\nfile:///home/me/secret.txt\nhttps://example.com/a.png\n",
    );
    expect(entries).toEqual([
      { name: "My Shot.png", mime: "image/png", fileUri: "file:///home/me/My%20Shot.png", kind: "image" },
      { name: "song.mp3", mime: "audio/mpeg", fileUri: "file:///home/me/song.mp3", kind: "audio" },
    ]);
  });

  it("needs the native read for empty, advertised-image and image-uri pastes", () => {
    expect(pasteNeedsNativeImage([], "")).toBe(true);
    expect(pasteNeedsNativeImage(["image/png", "text/plain"], "")).toBe(true);
    expect(pasteNeedsNativeImage(["text/uri-list"], "file:///tmp/a.png")).toBe(true);
    expect(pasteNeedsNativeImage(["text/plain"], "")).toBe(false);
    expect(pasteNeedsNativeImage(["text/uri-list"], "file:///tmp/song.mp3")).toBe(false);
  });

  it("sends an image attachment with no token text in the prompt", () => {
    const file = attachmentToPromptFile(
      attachment({ dataUrl: "data:image/png;base64,AQID" }),
      "look at this",
    );
    expect(file).toEqual({ uri: "data:image/png;base64,AQID", name: "file.png" });
    expect(file.mention).toBeUndefined();
  });
});

describe("shouldAttachPastedText", () => {
  it("keeps ordinary pastes inline", () => {
    expect(shouldAttachPastedText("")).toBe(false);
    expect(shouldAttachPastedText("fix this bug please")).toBe(false);
    expect(shouldAttachPastedText("a".repeat(PASTE_ATTACHMENT_BYTES))).toBe(false);
    expect(
      shouldAttachPastedText(
        Array.from({ length: PASTE_ATTACHMENT_LINES }, () => "x = 1").join("\n"),
      ),
    ).toBe(false);
  });

  it("attaches pastes over the byte limit, counting UTF-8 bytes", () => {
    expect(shouldAttachPastedText("a".repeat(PASTE_ATTACHMENT_BYTES + 1))).toBe(true);
    // 6,000 Arabic chars are ~12,000 UTF-8 bytes: inline. 9,000 cross 16 KiB.
    expect(shouldAttachPastedText("س".repeat(6000))).toBe(false);
    expect(shouldAttachPastedText("س".repeat(9000))).toBe(true);
  });

  it("attaches pastes over the line limit", () => {
    const lines = (count: number) =>
      Array.from({ length: count }, () => "x = 1").join("\n");
    expect(shouldAttachPastedText(lines(PASTE_ATTACHMENT_LINES + 1))).toBe(true);
    // A trailing newline does not invent an extra line.
    expect(shouldAttachPastedText(`${lines(PASTE_ATTACHMENT_LINES)}\n`)).toBe(false);
    expect(shouldAttachPastedText(`${lines(PASTE_ATTACHMENT_LINES + 1)}\n`)).toBe(true);
  });
});
