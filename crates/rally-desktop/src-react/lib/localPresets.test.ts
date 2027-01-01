import { describe, expect, it } from "vitest";

import type { ModelInfo } from "./api";
import {
  buildSavePayload,
  capabilityReport,
  compareProbes,
  localModelsByProvider,
  parseLocalPresetsState,
  planApply,
  validatePresetForm,
  type LocalPreset,
  type LocalPresetForm,
} from "./localPresets";

const ollamaModel: ModelInfo = {
  id: "qwen3:8b",
  modelID: "qwen3:8b",
  providerID: "ollama",
  name: "qwen3:8b",
  capabilities: { input: ["text"], output: ["text"], tools: true },
  limit: { context: 40960 },
};

const preset: LocalPreset = {
  id: "preset-1",
  name: "Desk coder",
  providerId: "ollama",
  modelId: "qwen3:8b",
  template: "",
  createdAt: 1,
  updatedAt: 1,
};

describe("parseLocalPresetsState", () => {
  it("keeps local presets and drops cloud or malformed rows", () => {
    const state = parseLocalPresetsState({
      presets: [
        { id: "a", name: "A", providerId: "ollama", modelId: "m1", template: "hi" },
        { id: "b", name: "B", providerId: "openai", modelId: "gpt-5" },
        { name: "no id", providerId: "vllm", modelId: "m2" },
      ],
      activePresetId: "a",
      previousSelection: { defaultModel: "gpt-5", providerId: "openai", effort: "high" },
    });
    expect(state.presets.map((p) => p.id)).toEqual(["a"]);
    expect(state.activePresetId).toBe("a");
    expect(state.previousSelection?.defaultModel).toBe("gpt-5");
  });

  it("tolerates an empty or missing payload", () => {
    expect(parseLocalPresetsState(null).presets).toEqual([]);
    expect(parseLocalPresetsState({}).presets).toEqual([]);
  });
});

describe("capabilityReport", () => {
  it("reports exactly what discovery said, nothing upgraded", () => {
    const report = capabilityReport(ollamaModel);
    expect(report.tools).toBe("supported");
    expect(report.vision).toBe("not-reported");
    expect(report.efforts).toEqual([]);
    expect(report.contextTokens).toBe(40960);
    expect(report.temperature).toBe("not-reported");
  });

  it("vision and efforts only when the catalog offers them", () => {
    const report = capabilityReport({
      ...ollamaModel,
      capabilities: { input: ["text", "image"], tools: false },
      variants: [{ id: "low" }, { id: "high" }],
    });
    expect(report.vision).toBe("supported");
    expect(report.tools).toBe("not-reported");
    expect(report.efforts).toEqual(["low", "high"]);
  });
});

describe("localModelsByProvider", () => {
  it("groups only the three local providers", () => {
    const grouped = localModelsByProvider([
      ollamaModel,
      { id: "gpt-5", providerID: "openai" },
      { id: "gemma", providerID: "lmstudio" },
    ]);
    expect(grouped.ollama).toHaveLength(1);
    expect(grouped.lmstudio).toHaveLength(1);
    expect(grouped.vllm).toHaveLength(0);
  });
});

describe("validatePresetForm", () => {
  const form: LocalPresetForm = {
    name: "Desk coder",
    providerId: "ollama",
    modelId: "qwen3:8b",
    effort: "",
    temperature: "",
    contextTokens: "",
    template: "",
  };

  it("accepts a plain preset", () => {
    expect(validatePresetForm(form, [])).toEqual({});
    expect(buildSavePayload(form)).toMatchObject({ providerId: "ollama", modelId: "qwen3:8b" });
  });

  it("refuses an effort the model does not offer", () => {
    const errors = validatePresetForm({ ...form, effort: "high" }, []);
    expect(errors.effort).toContain("no reasoning-effort variants");
    expect(validatePresetForm({ ...form, effort: "high" }, ["low", "high"])).toEqual({});
  });

  it("refuses out-of-range temperature and context", () => {
    expect(validatePresetForm({ ...form, temperature: "9" }, []).temperature).toBeTruthy();
    expect(validatePresetForm({ ...form, contextTokens: "-5" }, []).contextTokens).toBeTruthy();
  });
});

describe("planApply", () => {
  it("selects the local model with no warnings for a clean preset", () => {
    const plan = planApply(preset, [ollamaModel]);
    expect(plan.defaultModel).toBe("qwen3:8b");
    expect(plan.effort).toBeNull();
    expect(plan.warnings).toEqual([]);
  });

  it("warns instead of falling back when the server is gone", () => {
    const plan = planApply(preset, []);
    expect(plan.defaultModel).toBe("qwen3:8b");
    expect(plan.warnings[0]).toContain("No cloud fallback");
  });

  it("drops a stale effort and labels recorded-only settings", () => {
    const plan = planApply(
      { ...preset, effort: "high", temperature: 0.2, template: "Be terse." },
      [ollamaModel],
    );
    expect(plan.effort).toBeNull();
    expect(plan.warnings.join(" ")).toContain("isn't offered");
    expect(plan.warnings.join(" ")).toContain("not applied by Rally yet");
  });
});

describe("compareProbes", () => {
  it("fastest reachable first, unreachable last, no invented numbers", () => {
    const rows = compareProbes([
      { providerId: "vllm", endpoint: "http://127.0.0.1:8000/v1", reachable: false, message: "down" },
      { providerId: "ollama", endpoint: "http://127.0.0.1:11434/v1", reachable: true, pingMs: 40, message: "ok" },
      { providerId: "lmstudio", endpoint: "http://127.0.0.1:1234/v1", reachable: true, pingMs: 12, message: "ok" },
    ]);
    expect(rows.map((r) => r.providerId)).toEqual(["lmstudio", "ollama", "vllm"]);
    expect(rows[2].pingMs).toBeUndefined();
  });
});
