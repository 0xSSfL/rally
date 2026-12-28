import { describe, expect, it } from "vitest";

import type { ModelInfo } from "./api";
import { planApply, type LocalPreset } from "./localPresets";
import {
  decodeModelSelection,
  encodeModelSelection,
  resolveModelSelection,
} from "./modelSelection";

// Same id on a cloud provider (listed first) and on local Ollama: the
// exact ambiguity that must never route a local preset to the cloud model.
const cloud: ModelInfo = { id: "qwen3:8b", modelID: "qwen3:8b", providerID: "openai" };
const local: ModelInfo = { id: "qwen3:8b", modelID: "qwen3:8b", providerID: "ollama" };

describe("resolveModelSelection", () => {
  it("resolves an ambiguous same-id selection to the named local provider", () => {
    expect(resolveModelSelection([cloud, local], "qwen3:8b", "ollama")).toEqual({
      modelId: "qwen3:8b",
      providerId: "ollama",
    });
    expect(resolveModelSelection([local, cloud], "qwen3:8b", "openai")).toEqual({
      modelId: "qwen3:8b",
      providerId: "openai",
    });
  });

  it("refuses an ambiguous legacy bare id instead of taking the first match", () => {
    expect(resolveModelSelection([cloud, local], "qwen3:8b", "")).toBeNull();
  });

  it("resolves an unambiguous legacy bare id with its provider", () => {
    expect(resolveModelSelection([cloud], "qwen3:8b", "")).toEqual({
      modelId: "qwen3:8b",
      providerId: "openai",
    });
    // Catalog not loaded yet: keep the bare id; re-resolution happens when
    // the catalog arrives.
    expect(resolveModelSelection([], "qwen3:8b", "")).toEqual({
      modelId: "qwen3:8b",
      providerId: "",
    });
  });

  it("normalizes a provider-side modelID to the catalog id within its provider", () => {
    const row: ModelInfo = { id: "catalog-id", modelID: "provider-side", providerID: "vllm" };
    expect(resolveModelSelection([row], "provider-side", "vllm")).toEqual({
      modelId: "catalog-id",
      providerId: "vllm",
    });
    // The same provider-side id under another provider is not a match.
    expect(resolveModelSelection([row], "provider-side", "ollama")).toEqual({
      modelId: "provider-side",
      providerId: "ollama",
    });
  });

  it("keeps the named provider on a catalog miss (no cloud fallback)", () => {
    expect(resolveModelSelection([cloud], "qwen3:8b", "ollama")).toEqual({
      modelId: "qwen3:8b",
      providerId: "ollama",
    });
  });

  it("round-trips the option encoding", () => {
    const selection = { modelId: "a/b:c", providerId: "ollama" };
    expect(decodeModelSelection(encodeModelSelection(selection))).toEqual(selection);
    expect(decodeModelSelection("bare-id")).toEqual({ modelId: "bare-id", providerId: "" });
  });
});

describe("preset apply selection", () => {
  it("persists provider+model together so the composer resolves local", () => {
    const preset: LocalPreset = {
      id: "preset-1",
      name: "Desk coder",
      providerId: "ollama",
      modelId: "qwen3:8b",
      template: "",
      createdAt: 1,
      updatedAt: 1,
    };
    const plan = planApply(preset, [cloud, local]);
    expect(plan.providerId).toBe("ollama");
    expect(
      resolveModelSelection([cloud, local], plan.defaultModel, plan.providerId),
    ).toEqual({ modelId: "qwen3:8b", providerId: "ollama" });
  });
});
