// @ts-expect-error node types are not part of the browser tsconfig; vitest runs this in node
import { readFileSync, statSync } from "node:fs";
// @ts-expect-error node types are not part of the browser tsconfig; vitest runs this in node
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

// Speed budget (division 10): the mono face ships in every desktop bundle and
// is fetched before code/terminal text can paint in it. The upstream TTFs
// totalled 1.67 MB; the WOFF2 conversions (full glyph set) total ~385 KB.
// Keep it that way: no TTF @font-face sources, and a hard size ceiling.
const css = readFileSync(fileURLToPath(new URL("../index.css", import.meta.url)), "utf8");
const fontsDir = fileURLToPath(new URL("../../assets/fonts/", import.meta.url));

describe("bundled fonts", () => {
  it("loads OpenMono as woff2, never ttf", () => {
    for (const face of ["Regular", "Bold", "Italic"]) {
      expect(css).toContain(`OpenMono-${face}.woff2") format("woff2")`);
      expect(css).not.toContain(`OpenMono-${face}.ttf`);
    }
  });

  it("keeps the three OpenMono faces under 450 KB total", () => {
    const total = ["Regular", "Bold", "Italic"].reduce(
      (sum, face) => sum + statSync(`${fontsDir}OpenMono-${face}.woff2`).size,
      0,
    );
    expect(total).toBeLessThan(450_000);
  });
});
