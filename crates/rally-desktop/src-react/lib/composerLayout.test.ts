import { describe, expect, it } from "vitest";

import { composerLayout } from "./composerLayout";

describe("composerLayout", () => {
  it("both bars open at 1160 (~322px composer) is tight: no badge, short effort", () => {
    const layout = composerLayout(322);
    expect(layout.density).toBe("tight");
    expect(layout.showQuotaBadge).toBe(false);
    expect(layout.effortLabel).toBe("short");
    expect(layout.pickerWidth).toBe(322);
    expect(layout.providerColumnWidth).toBe(112);
  });

  it("compact keeps the badge", () => {
    const layout = composerLayout(520);
    expect(layout.density).toBe("compact");
    expect(layout.showQuotaBadge).toBe(true);
    expect(layout.pickerWidth).toBe(520);
  });

  it("wide shows everything and caps the picker at 520", () => {
    const layout = composerLayout(736);
    expect(layout.density).toBe("wide");
    expect(layout.effortLabel).toBe("full");
    expect(layout.pickerWidth).toBe(520);
    expect(layout.providerColumnWidth).toBe(180);
  });

  it("picker never exceeds composer width, floor 280 for tiny widths", () => {
    expect(composerLayout(400).pickerWidth).toBe(400);
    expect(composerLayout(200).pickerWidth).toBe(280);
  });
});
