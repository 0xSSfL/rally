import { describe, expect, it } from "vitest";

import {
  generatedImageRelativePath,
  isImageGenerationModel,
  isOpenAiProvider,
  OPENAI_IMAGE_GENERATION_LINES,
} from "./imageGeneration";

describe("OpenAI image generation capability copy", () => {
  it("names the methods that work and the one that does not", () => {
    const copy = OPENAI_IMAGE_GENERATION_LINES.join(" ");
    expect(copy).toContain("gpt-image-2");
    expect(copy).toContain("Codex sign-in");
    expect(copy).toContain("API key");
    expect(copy).toContain("does not work with “Sign in with ChatGPT” token sharing");
    expect(copy).toContain("OpenAI preview limitation");
  });

  it("says it is always on, with no experimental label", () => {
    const copy = OPENAI_IMAGE_GENERATION_LINES.join(" ");
    expect(copy).toContain("Always on — nothing to enable");
    expect(copy.toLowerCase()).not.toContain("experimental");
  });

  it("says how to switch connection method", () => {
    const copy = OPENAI_IMAGE_GENERATION_LINES.join(" ");
    expect(copy).toContain("rally auth login");
    expect(copy).toContain("/connect");
    expect(copy).toContain("rally auth switch openai");
  });

  it("recognises the OpenAI provider without matching lookalikes", () => {
    expect(isOpenAiProvider("openai")).toBe(true);
    expect(isOpenAiProvider("OpenAI")).toBe(true);
    expect(isOpenAiProvider("custom", "OpenAI")).toBe(true);
    expect(isOpenAiProvider("openai-compatible", "OpenAI-compatible")).toBe(false);
    expect(isOpenAiProvider("anthropic", "Anthropic")).toBe(false);
    expect(isOpenAiProvider(undefined)).toBe(false);
  });

  it("recognises image-generation models by id or declared output", () => {
    expect(isImageGenerationModel({ id: "gpt-image-2" })).toBe(true);
    expect(isImageGenerationModel({ id: "x", modelID: "openai/gpt-image-1" })).toBe(true);
    expect(
      isImageGenerationModel({ id: "imagen", capabilities: { output: ["image"] } }),
    ).toBe(true);
    expect(isImageGenerationModel({ id: "gpt-5.2" })).toBe(false);
    expect(
      isImageGenerationModel({ id: "gpt-5.2", capabilities: { output: ["text"] } }),
    ).toBe(false);
  });
});

describe("generatedImageRelativePath", () => {
  it("previews images inside the session workspace", () => {
    expect(generatedImageRelativePath("/home/me/proj", "/home/me/proj/assets/cat.png")).toBe("assets/cat.png");
    expect(generatedImageRelativePath("/home/me/proj/", "assets/cat.jpg")).toBe("assets/cat.jpg");
  });
  it("refuses escapes, siblings and non-images", () => {
    expect(generatedImageRelativePath("/home/me/proj", "/home/me/proj2/cat.png")).toBeNull();
    expect(generatedImageRelativePath("/home/me/proj", "/home/me/proj/../secret.png")).toBeNull();
    expect(generatedImageRelativePath("/home/me/proj", "/etc/passwd")).toBeNull();
    expect(generatedImageRelativePath(undefined, "/home/me/proj/cat.png")).toBeNull();
    expect(generatedImageRelativePath("/home/me/proj", "/home/me/proj/cat.txt")).toBeNull();
  });
});
