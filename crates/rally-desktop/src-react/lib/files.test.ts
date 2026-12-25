import { describe, expect, it } from "vitest";

import { encodeFilePath, isImagePath, isMarkdownPath, normalizePath } from "./files";

describe("isImagePath", () => {
  it("accepts image extensions case-insensitively", () => {
    for (const path of ["a.png", "dir/photo.JPG", "x.webp", "icon.svg", "a.avif"]) {
      expect(isImagePath(path)).toBe(true);
    }
  });

  it("rejects text, binary and extensionless files", () => {
    for (const path of ["a.ts", "binary.bin", "README", "archive.tar.gz", "png"]) {
      expect(isImagePath(path)).toBe(false);
    }
  });
});

describe("isMarkdownPath", () => {
  it("accepts md/markdown/mdx only", () => {
    expect(isMarkdownPath("README.md")).toBe(true);
    expect(isMarkdownPath("notes.MARKDOWN")).toBe(true);
    expect(isMarkdownPath("page.mdx")).toBe(true);
    expect(isMarkdownPath("a.ts")).toBe(false);
    expect(isMarkdownPath("md")).toBe(false);
  });
});

describe("path helpers", () => {
  it("normalizes separators and trailing slashes", () => {
    expect(normalizePath("src\\app.ts")).toBe("src/app.ts");
    expect(normalizePath("./src/")).toBe("src");
    expect(normalizePath(".")).toBe("");
  });

  it("encodes each segment, never the slashes", () => {
    expect(encodeFilePath("my dir/a#b.png")).toBe("my%20dir/a%23b.png");
  });
});
