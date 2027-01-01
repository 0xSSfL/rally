import { describe, expect, it } from "vitest";

import {
  PROVIDER_LOGO_MARKS,
  providerLogoMark,
  providerMonogram,
} from "./providerLogo";

describe("providerLogoMark", () => {
  it("resolves the providers from the model selector screenshot", () => {
    for (const id of ["opencode", "openrouter", "openai"]) {
      expect(providerLogoMark(id), id).not.toBeNull();
    }
    // Unknown/custom providers fall back to a monogram, never a wrong logo.
    expect(providerLogoMark("token-harbor")).toBeNull();
    expect(providerLogoMark("adaption-labs")).toBeNull();
    expect(providerLogoMark("100millionseek")).toBeNull();
  });

  it("resolves aliases and account-suffixed ids to the base provider", () => {
    expect(providerLogoMark("opencode-go")).toBe(PROVIDER_LOGO_MARKS.opencode);
    expect(providerLogoMark("openai-account-1")).toBe(PROVIDER_LOGO_MARKS.openai);
    expect(providerLogoMark("google-vertex")).toBe(PROVIDER_LOGO_MARKS.vertex);
    expect(providerLogoMark("github-copilot")).toBe(
      PROVIDER_LOGO_MARKS.githubcopilot,
    );
    expect(providerLogoMark(" Anthropic ")).toBe(PROVIDER_LOGO_MARKS.anthropic);
  });

  it("never loose-substring matches a brand", () => {
    expect(providerLogoMark("notopenai")).toBeNull();
    expect(providerLogoMark("openaiish")).toBeNull();
    expect(providerLogoMark("openai-cheap-clone")).toBeNull();
    expect(providerLogoMark("google-foo")).toBeNull();
    expect(providerLogoMark("meta-foo")).toBeNull();
    expect(providerLogoMark("openai-compatible")).toBeNull();
    expect(providerLogoMark("llama-cpp")).toBeNull();
    expect(providerLogoMark("aws-foo")).toBeNull();
    expect(providerLogoMark("github_copilot")).toBe(
      PROVIDER_LOGO_MARKS.githubcopilot,
    );
    expect(providerLogoMark("")).toBeNull();
    expect(providerLogoMark("__free")).toBeNull();
  });

  it("every bundled mark has path data and a colour", () => {
    for (const [id, mark] of Object.entries(PROVIDER_LOGO_MARKS)) {
      expect(mark.paths.length, id).toBeGreaterThan(0);
      expect(mark.paths.every((path) => path.length > 10), id).toBe(true);
      expect(mark.color, id).toMatch(/^#[0-9a-f]{6}$/i);
      expect(mark.colorLight, id).toMatch(/^#[0-9a-f]{6}$/i);
    }
  });
});

describe("providerMonogram", () => {
  it("builds initials from the display name with a stable hue", () => {
    expect(providerMonogram("token-harbor", "Token Harbor").initials).toBe("TH");
    expect(providerMonogram("adaption-labs", "Adaption Labs").initials).toBe("AL");
    expect(providerMonogram("100millionseek", "100MillionSeek").initials).toBe("10");
    const a = providerMonogram("token-harbor", "Token Harbor");
    const b = providerMonogram("token-harbor", "Token Harbor");
    expect(a.hue).toBe(b.hue);
    expect(a.hue).toBeGreaterThanOrEqual(0);
    expect(a.hue).toBeLessThan(360);
  });
});
