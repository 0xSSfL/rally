import { describe, expect, it } from "vitest";

import {
  cycleVariant,
  MODEL_VARIANT_STORAGE_KEY,
  modelRefsDiffer,
  modelVariantKey,
  normalizeVariant,
  persistVariant,
  readPersistedVariant,
  resolveVariant,
  variantForModelChange,
  variantIds,
  variantLabel,
  variantOptions,
  variantShortLabel,
  type ModelVariantStorage,
} from "./modelVariants";

// The verified catalog row: opencode/deepseek-v4.1-flash-free.
const DEEPSEEK = [{ id: "low" }, { id: "high" }, { id: "max" }];
const DEEPSEEK_PROVIDER = "opencode";
const DEEPSEEK_MODEL = "deepseek-v4.1-flash-free";

function memoryStorage(initial: Record<string, string> = {}): ModelVariantStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
  };
}

describe("variantOptions", () => {
  it("DeepSeek offers Default, Low, High, Max in catalog order — no Medium", () => {
    expect(variantIds(DEEPSEEK)).toEqual(["low", "high", "max"]);
    expect(variantOptions(DEEPSEEK)).toEqual([null, "low", "high", "max"]);
    expect(variantOptions(DEEPSEEK).map(variantLabel)).toEqual([
      "Default",
      "Low",
      "High",
      "Max",
    ]);
    expect(variantOptions(DEEPSEEK)).not.toContain("medium");
  });

  it("a high-only model offers no Max", () => {
    const options = variantOptions([{ id: "high" }]);
    expect(options).toEqual([null, "high"]);
    expect(options).not.toContain("max");
    expect(cycleVariant(null, [{ id: "high" }])).toBe("high");
    expect(cycleVariant("high", [{ id: "high" }])).toBeNull();
  });

  it("empty or missing variants are Default-only", () => {
    expect(variantOptions([])).toEqual([null]);
    expect(variantOptions(undefined)).toEqual([null]);
    expect(variantOptions(null)).toEqual([null]);
    expect(cycleVariant(null, [])).toBeNull();
    expect(cycleVariant(null, undefined)).toBeNull();
  });

  it("drops malformed rows, duplicates and the default sentinel", () => {
    expect(
      variantIds([
        { id: "default" },
        { id: "" },
        { id: "low" },
        { id: "low" },
        { id: "max" },
      ]),
    ).toEqual(["low", "max"]);
  });

  it("labels none as thinking off and capitalizes other ids as-is", () => {
    expect(variantLabel("none")).toBe("None (thinking off)");
    expect(variantShortLabel("none")).toBe("None");
    expect(variantLabel(null)).toBe("Default");
    expect(variantLabel("max")).toBe("Max");
    expect(variantLabel("xhigh")).toBe("Xhigh");
  });
});

describe("cycleVariant", () => {
  it("cycles default -> low -> high -> max -> default, wrapping at max", () => {
    expect(cycleVariant(null, DEEPSEEK)).toBe("low");
    expect(cycleVariant("low", DEEPSEEK)).toBe("high");
    expect(cycleVariant("high", DEEPSEEK)).toBe("max");
    expect(cycleVariant("max", DEEPSEEK)).toBeNull();
  });

  it("a stale current choice resets to Default instead of guessing", () => {
    expect(cycleVariant("medium", DEEPSEEK)).toBeNull();
  });
});

describe("resolveVariant / variantForModelChange", () => {
  it("resets a stale medium on DeepSeek to Default, never mapping it", () => {
    expect(resolveVariant("medium", DEEPSEEK)).toBeNull();
    expect(
      variantForModelChange("medium", DEEPSEEK, { present: false, variant: null }),
    ).toBeNull();
  });

  it("keeps the current variant only when the new model offers it", () => {
    expect(
      variantForModelChange("high", [{ id: "low" }, { id: "high" }], {
        present: false,
        variant: null,
      }),
    ).toBe("high");
    // Max is not silently downgraded to the nearest offered effort.
    expect(
      variantForModelChange("max", [{ id: "low" }, { id: "high" }], {
        present: false,
        variant: null,
      }),
    ).toBeNull();
    expect(
      variantForModelChange("max", [], { present: false, variant: null }),
    ).toBeNull();
  });

  it("a remembered choice wins over keep-current, explicit Default included", () => {
    expect(
      variantForModelChange("high", DEEPSEEK, { present: true, variant: "max" }),
    ).toBe("max");
    expect(
      variantForModelChange("high", DEEPSEEK, { present: true, variant: null }),
    ).toBeNull();
    // A remembered id the catalog no longer offers resets, not maps.
    expect(
      variantForModelChange("high", DEEPSEEK, { present: true, variant: "medium" }),
    ).toBeNull();
  });
});

describe("per-model persistence", () => {
  it("stores under rally.model-variant keyed by provider/model", () => {
    const storage = memoryStorage();
    persistVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, "max", storage);
    expect(modelVariantKey(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL)).toBe(
      "opencode/deepseek-v4.1-flash-free",
    );
    expect(JSON.parse(storage.data.get(MODEL_VARIANT_STORAGE_KEY) ?? "{}")).toEqual({
      "opencode/deepseek-v4.1-flash-free": "max",
    });
    expect(
      readPersistedVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, DEEPSEEK, storage),
    ).toEqual({ present: true, variant: "max" });
    // Another model has no remembered choice.
    expect(readPersistedVariant("opencode", "other", DEEPSEEK, storage)).toEqual({
      present: false,
      variant: null,
    });
  });

  it("remembers an explicit Default as present", () => {
    const storage = memoryStorage();
    persistVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, "max", storage);
    persistVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, null, storage);
    expect(
      readPersistedVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, DEEPSEEK, storage),
    ).toEqual({ present: true, variant: null });
  });

  it("resets a stale remembered medium when validated against the catalog", () => {
    const storage = memoryStorage({
      [MODEL_VARIANT_STORAGE_KEY]: JSON.stringify({
        "opencode/deepseek-v4.1-flash-free": "medium",
      }),
    });
    expect(
      readPersistedVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, DEEPSEEK, storage),
    ).toEqual({ present: true, variant: null });
    // Before the catalog loads the raw choice survives for later validation.
    expect(
      readPersistedVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, undefined, storage),
    ).toEqual({ present: true, variant: "medium" });
  });

  it("ignores malformed storage and unknown models", () => {
    const storage = memoryStorage({ [MODEL_VARIANT_STORAGE_KEY]: "{nope" });
    expect(
      readPersistedVariant(DEEPSEEK_PROVIDER, DEEPSEEK_MODEL, DEEPSEEK, storage),
    ).toEqual({ present: false, variant: null });
    expect(readPersistedVariant("", DEEPSEEK_MODEL, DEEPSEEK, storage)).toEqual({
      present: false,
      variant: null,
    });
    persistVariant("", DEEPSEEK_MODEL, "max", storage);
    expect(storage.data.get(MODEL_VARIANT_STORAGE_KEY)).toBe("{nope");
  });
});

describe("normalizeVariant / modelRefsDiffer", () => {
  it("treats missing, empty and default as Default", () => {
    expect(normalizeVariant(undefined)).toBeNull();
    expect(normalizeVariant(null)).toBeNull();
    expect(normalizeVariant("")).toBeNull();
    expect(normalizeVariant("default")).toBeNull();
    expect(normalizeVariant("max")).toBe("max");
  });

  it("a variant-only change differs, so the session switch fires", () => {
    const base = { id: DEEPSEEK_MODEL, providerID: DEEPSEEK_PROVIDER };
    expect(modelRefsDiffer({ ...base, variant: "max" }, { ...base })).toBe(true);
    expect(
      modelRefsDiffer({ ...base, variant: "max" }, { ...base, variant: "high" }),
    ).toBe(true);
    expect(
      modelRefsDiffer({ ...base, variant: "max" }, { ...base, variant: "max" }),
    ).toBe(false);
    // The server's "default" sentinel equals a missing variant.
    expect(modelRefsDiffer({ ...base }, { ...base, variant: "default" })).toBe(false);
    expect(modelRefsDiffer({ ...base, variant: "max" }, null)).toBe(true);
    expect(modelRefsDiffer(null, null)).toBe(false);
  });
});
