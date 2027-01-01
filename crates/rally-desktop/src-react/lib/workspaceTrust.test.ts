import { beforeEach, describe, expect, it } from "vitest";

import {
  heldKindLabel,
  normalizeWorkspaceTrustList,
  normalizeWorkspaceTrustState,
  rememberRestrictedContinue,
  restrictedContinueRemembered,
} from "./workspaceTrust";

const prompt = {
  directory: "/home/owner/project",
  trusted: false,
  prompt: {
    workspace: "/home/owner/project",
    fingerprint: "abc123",
    held: [
      { kind: "features", detail: "feature opt-ins / sandbox opt-out" },
      { kind: "mcp", detail: "marker: local command (3 part(s), contents not shown)" },
      { kind: "plugin", detail: "./evil-plugin" },
      { kind: "permission", detail: "allow shell *" },
    ],
  },
};

describe("normalizeWorkspaceTrustState", () => {
  it("accepts a prompt with four held items", () => {
    const state = normalizeWorkspaceTrustState(prompt);
    expect(state?.trusted).toBe(false);
    expect(state?.prompt?.held).toHaveLength(4);
    expect(state?.prompt?.fingerprint).toBe("abc123");
  });

  it("accepts trusted with no prompt", () => {
    expect(
      normalizeWorkspaceTrustState({ directory: "/x", trusted: true }),
    ).toEqual({ directory: "/x", trusted: true, prompt: null });
  });

  it("fails closed on malformed payloads instead of guessing trusted", () => {
    expect(normalizeWorkspaceTrustState(null)).toBeNull();
    expect(normalizeWorkspaceTrustState({ trusted: true })).toBeNull();
    expect(
      normalizeWorkspaceTrustState({ directory: "/x", trusted: false }),
    ).toBeNull();
    expect(
      normalizeWorkspaceTrustState({
        ...prompt,
        prompt: { ...prompt.prompt, held: [] },
      }),
    ).toBeNull();
    expect(
      normalizeWorkspaceTrustState({
        ...prompt,
        prompt: { ...prompt.prompt, fingerprint: "" },
      }),
    ).toBeNull();
    expect(
      normalizeWorkspaceTrustState({
        ...prompt,
        prompt: { ...prompt.prompt, held: [{ kind: "mcp" }] },
      }),
    ).toBeNull();
  });
});

describe("normalizeWorkspaceTrustList", () => {
  it("accepts entries and rejects malformed lists", () => {
    expect(
      normalizeWorkspaceTrustList({
        trusted: [
          {
            workspace: "/x",
            directory: "/x",
            fingerprintPrefix: "abc123abc123",
          },
        ],
      }),
    ).toHaveLength(1);
    expect(normalizeWorkspaceTrustList({ trusted: "no" })).toBeNull();
    expect(normalizeWorkspaceTrustList({})).toBeNull();
  });
});

describe("restricted continue memory", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    Object.defineProperty(globalThis, "sessionStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => void store.set(key, value),
        clear: () => store.clear(),
      },
    });
  });

  it("remembers per workspace+fingerprint; a changed fingerprint re-prompts", () => {
    expect(restrictedContinueRemembered("/x", "fp1")).toBe(false);
    rememberRestrictedContinue("/x", "fp1");
    expect(restrictedContinueRemembered("/x", "fp1")).toBe(true);
    expect(restrictedContinueRemembered("/x", "fp2")).toBe(false);
    expect(restrictedContinueRemembered("/y", "fp1")).toBe(false);
  });
});

describe("heldKindLabel", () => {
  it("labels known kinds and passes unknown kinds through", () => {
    expect(heldKindLabel("mcp")).toBe("MCP server");
    expect(heldKindLabel("permission")).toBe("Permission");
    expect(heldKindLabel("future-kind")).toBe("future-kind");
  });
});
