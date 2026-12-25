import { beforeEach, describe, expect, it, vi } from "vitest";

const apiMock = vi.hoisted(() => vi.fn());
vi.mock("./api", () => ({ api: apiMock }));

import {
  denialTitle,
  getSandboxDenials,
  getSandboxState,
  normalizeDenial,
  normalizeDenials,
  normalizeSandboxState,
  pendingDenials,
  resolveSandboxDenial,
  SANDBOX_AUTO_ALLOW_WARNING,
  SANDBOX_EXPLANATION,
  SANDBOX_NOTES,
  SANDBOX_SSH_WARNING,
  sandboxBadge,
  sandboxUnavailableWarning,
  truncateCommand,
  updateSandbox,
  validateDomainPattern,
  validateLocalPort,
  type SandboxState,
} from "./sandbox";

const FULL: SandboxState = {
  enabled: true,
  source: "default",
  bwrapAvailable: true,
  detail: "bubblewrap 0.9",
  allowedDomains: ["github.com", "*.npmjs.org"],
  deniedDomains: ["evil.example.com"],
  allowLocalPorts: [5432, 11434],
  allowSshAgent: false,
  autoAllowBash: false,
  landlockAvailable: true,
};

const EMPTY: SandboxState = {
  enabled: false,
  source: "default",
  bwrapAvailable: false,
  detail: "",
  allowedDomains: [],
  deniedDomains: [],
  allowLocalPorts: [],
  allowSshAgent: false,
  autoAllowBash: false,
  landlockAvailable: false,
};

beforeEach(() => apiMock.mockReset());

describe("normalizeSandboxState", () => {
  it("passes through a well-formed contract payload", () => {
    expect(normalizeSandboxState(FULL)).toEqual(FULL);
  });

  it("is tolerant of an old P1 server missing the new fields", () => {
    expect(
      normalizeSandboxState({ enabled: true, bwrapAvailable: true, detail: "bwrap 0.9" }),
    ).toEqual({ ...EMPTY, enabled: true, bwrapAvailable: true, detail: "bwrap 0.9" });
  });

  it("is fail-closed: only literal true counts, junk list entries drop", () => {
    expect(
      normalizeSandboxState({
        enabled: "yes",
        bwrapAvailable: 1,
        allowedDomains: ["github.com", 42, "", null],
        deniedDomains: "evil.example.com",
        allowLocalPorts: [5432, 0, 70000, 1.5, "80"],
        allowSshAgent: "true",
        autoAllowBash: 1,
        landlockAvailable: "yes",
      }),
    ).toEqual({ ...EMPTY, allowedDomains: ["github.com"], allowLocalPorts: [5432] });
    expect(normalizeSandboxState({})).toEqual(EMPTY);
  });

  it("rejects non-object payloads instead of guessing", () => {
    expect(normalizeSandboxState(null)).toBeNull();
    expect(normalizeSandboxState("on")).toBeNull();
    expect(normalizeSandboxState([{ enabled: true }])).toBeNull();
  });
});

describe("sandbox API", () => {
  it("GETs /rally/sandbox", async () => {
    apiMock.mockResolvedValue(FULL);
    await expect(getSandboxState()).resolves.toEqual(FULL);
    expect(apiMock).toHaveBeenCalledWith("/rally/sandbox");
  });

  it("throws when GET answers without a state", async () => {
    apiMock.mockResolvedValue(null);
    await expect(getSandboxState()).rejects.toThrow(/without a sandbox state/);
  });

  it("POSTs a subset patch and uses the returned state", async () => {
    apiMock.mockResolvedValue({ ...FULL, allowedDomains: ["crates.io"] });
    await expect(updateSandbox({ allowedDomains: ["crates.io"] })).resolves.toMatchObject({
      allowedDomains: ["crates.io"],
    });
    expect(apiMock).toHaveBeenCalledWith("/rally/sandbox", {
      method: "POST",
      body: { allowedDomains: ["crates.io"] },
    });
  });


  it("re-reads with GET when POST answers without a state", async () => {
    apiMock.mockResolvedValueOnce(undefined).mockResolvedValueOnce(FULL);
    await expect(updateSandbox({ autoAllowBash: true })).resolves.toEqual(FULL);
    expect(apiMock).toHaveBeenCalledTimes(2);
    expect(apiMock).toHaveBeenLastCalledWith("/rally/sandbox");
  });
});

describe("validateDomainPattern", () => {
  it("accepts exact hosts and normalises case / trailing dot", () => {
    expect(validateDomainPattern(" GitHub.com. ")).toEqual({ ok: true, value: "github.com" });
    expect(validateDomainPattern("localhost")).toEqual({ ok: true, value: "localhost" });
    expect(validateDomainPattern("127.0.0.1")).toEqual({ ok: true, value: "127.0.0.1" });
    expect(validateDomainPattern("a-b.c-d.example.co.uk")).toEqual({
      ok: true,
      value: "a-b.c-d.example.co.uk",
    });
  });

  it("accepts *.domain wildcards", () => {
    expect(validateDomainPattern("*.github.com")).toEqual({ ok: true, value: "*.github.com" });
    expect(validateDomainPattern("*.api.example.co.uk")).toEqual({
      ok: true,
      value: "*.api.example.co.uk",
    });
  });

  it("rejects schemes, ports, paths and bare wildcards", () => {
    for (const bad of [
      "https://github.com",
      "github.com:443",
      "github.com/path",
      "*",
      "*.*",
      "*.com",
      "api.*.github.com",
      "*github.com",
    ]) {
      const result = validateDomainPattern(bad);
      expect(result.ok, bad).toBe(false);
    }
  });

  it("rejects malformed hosts", () => {
    for (const bad of ["", "  ", "-bad.com", "bad-.com", "bad..com", "bad_host.com", "999.1.1.1", ".github.com"]) {
      expect(validateDomainPattern(bad).ok, bad).toBe(false);
    }
  });
});

describe("validateLocalPort", () => {
  it("accepts 1-65535 integers", () => {
    expect(validateLocalPort("5432")).toEqual({ ok: true, value: 5432 });
    expect(validateLocalPort(" 1 ")).toEqual({ ok: true, value: 1 });
    expect(validateLocalPort("65535")).toEqual({ ok: true, value: 65535 });
  });

  it("rejects out-of-range and non-numeric input", () => {
    for (const bad of ["", "0", "65536", "-1", "80.5", "http", "80a"]) {
      expect(validateLocalPort(bad).ok, bad).toBe(false);
    }
  });
});

describe("denials", () => {
  const ROW = {
    id: "den_1",
    host: "registry.npmjs.org",
    port: 443,
    command: "npm install left-pad",
    cwd: "/home/user/Work/rally",
    workspace: "/home/user/Work/rally",
    sessionId: "ses_1",
    createdAt: "2026-12-24T05:00:00Z",
    status: "pending",
  };

  it("normalises the contract payload and filters to pending", () => {
    const denials = normalizeDenials({
      denials: [ROW, { ...ROW, id: "den_2", status: "allowed" }, { host: "no-id.example" }, "junk"],
    });
    expect(denials).toHaveLength(2);
    expect(denials[0]).toEqual(ROW);
    expect(pendingDenials(denials).map((denial) => denial.id)).toEqual(["den_1"]);
  });

  it("tolerates a bare array, missing fields and junk payloads", () => {
    expect(normalizeDenials([ROW])).toHaveLength(1);
    expect(normalizeDenials(null)).toEqual([]);
    expect(normalizeDenials({ denials: "nope" })).toEqual([]);
    expect(normalizeDenial({ id: "den_9", host: "example.com" })).toEqual({
      id: "den_9",
      host: "example.com",
      port: null,
      command: "",
      cwd: "",
      workspace: "",
      sessionId: "",
      createdAt: "",
      status: "pending",
    });
    expect(normalizeDenial({ id: "den_9" })).toBeNull();
  });

  it("GETs /rally/sandbox/denials", async () => {
    apiMock.mockResolvedValue({ denials: [ROW] });
    await expect(getSandboxDenials()).resolves.toEqual([ROW]);
    expect(apiMock).toHaveBeenCalledWith("/rally/sandbox/denials");
  });

  it("POSTs each action with its retry flag to the denial id", async () => {
    apiMock.mockResolvedValue({
      denial: { ...ROW, status: "allowed" },
      retryShellId: "sh_42",
    });
    await expect(resolveSandboxDenial("den_1", "allow_once", true)).resolves.toEqual({
      denial: { ...ROW, status: "allowed" },
      retryShellId: "sh_42",
      retryError: undefined,
    });
    expect(apiMock).toHaveBeenCalledWith("/rally/sandbox/denials/den_1", {
      method: "POST",
      body: { action: "allow_once", retry: true },
    });

    apiMock.mockResolvedValue({ denial: { ...ROW, status: "denied" } });
    await resolveSandboxDenial("den_1", "deny", false);
    expect(apiMock).toHaveBeenLastCalledWith("/rally/sandbox/denials/den_1", {
      method: "POST",
      body: { action: "deny", retry: false },
    });

    apiMock.mockResolvedValue({ denial: { ...ROW, status: "allowed" }, retryError: "boom" });
    await expect(resolveSandboxDenial("den/1", "always", true)).resolves.toMatchObject({
      retryError: "boom",
    });
    expect(apiMock).toHaveBeenLastCalledWith("/rally/sandbox/denials/den%2F1", {
      method: "POST",
      body: { action: "always", retry: true },
    });
  });

  it("resolves honestly when the server answers without a denial", async () => {
    apiMock.mockResolvedValue(null);
    await expect(resolveSandboxDenial("den_1", "allow_once", true)).resolves.toEqual({
      denial: null,
    });
  });

  it("titles and truncates for the card", () => {
    expect(denialTitle(normalizeDenial(ROW)!)).toBe(
      "Sandbox blocked network: registry.npmjs.org:443",
    );
    expect(denialTitle(normalizeDenial({ id: "d", host: "example.com" })!)).toBe(
      "Sandbox blocked network: example.com",
    );
    expect(truncateCommand("npm   install\n left-pad")).toBe("npm install left-pad");
    const long = truncateCommand("x".repeat(200));
    expect(long).toHaveLength(140);
    expect(long.endsWith("…")).toBe(true);
  });
});

describe("sandboxBadge", () => {
  it("shows nothing when off or unknown", () => {
    expect(sandboxBadge(null)).toBeNull();
    expect(sandboxBadge({ ...FULL, enabled: false })).toBeNull();
    expect(sandboxBadge({ ...EMPTY, enabled: false })).toBeNull();
  });

  it("shows Sandboxed with the allowlist size when enabled and available", () => {
    const badge = sandboxBadge(FULL);
    expect(badge?.kind).toBe("sandboxed");
    expect(badge?.label).toBe("Sandboxed");
    expect(badge?.title).toContain("network limited to 2 allowed domains");
    expect(badge?.title).toContain("This session's agent shell commands");
    expect(badge?.title).toContain("its own bubblewrap sandbox, bound to its worktree");
    expect(badge?.title).toContain("Terminal tabs are not sandboxed");
    expect(badge?.title).not.toContain("P1");
    expect(sandboxBadge({ ...FULL, allowedDomains: [] })?.title).toContain(
      "no network domains allowed",
    );
  });

  it("warns instead of claiming Sandboxed when bwrap is unavailable", () => {
    // Default-on: loud unsandboxed fallback, not fail-closed.
    const badge = sandboxBadge({ ...FULL, bwrapAvailable: false, detail: "install bubblewrap" });
    expect(badge?.kind).toBe("unavailable");
    expect(badge?.label).toBe("Sandbox unavailable");
    expect(badge?.title).toContain("on by default");
    expect(badge?.title).toContain("UNSANDBOXED with a warning");
    expect(badge?.title).toContain("install bubblewrap");
    // Explicitly on: fail-closed.
    const explicit = sandboxBadge({
      ...FULL,
      source: "config",
      bwrapAvailable: false,
      detail: "install bubblewrap",
    });
    expect(explicit?.title).toContain("explicitly on");
    expect(explicit?.title).toContain("refused (fail-closed)");
    expect(explicit?.title).toContain("install bubblewrap");
  });
});

describe("sandbox copy", () => {
  it("explains the locked room and the allowlist honestly, no P1 leftovers", () => {
    expect(SANDBOX_EXPLANATION).toContain("locked room");
    expect(SANDBOX_EXPLANATION).toContain("deny-by-default");
    const notes = SANDBOX_NOTES.join(" ");
    expect(notes).toContain("on by default");
    expect(notes).toContain("UNSANDBOXED with a loud warning");
    expect(notes).toContain("fail-closed");
    expect(notes).toContain("allowlist");
    expect(notes).toContain("Denied domains win");
    expect(notes).toContain("every agent and subagent session gets its own sandbox instance bound to its worktree");
    expect(notes).toContain("policy above is inherited");
    expect(notes).toContain("Approvals are scoped to that session and host");
    expect(notes).toContain("Shared workspace means shared files");
    expect(notes).toContain("Terminal tabs are excluded");
    expect(notes).toContain("not a security boundary");
    expect(`${SANDBOX_EXPLANATION} ${notes}`).not.toContain("P1");
    expect(`${SANDBOX_EXPLANATION} ${notes}`).not.toContain("No network");
  });

  it("warns plainly about the SSH agent and auto-allow toggles", () => {
    expect(SANDBOX_SSH_WARNING).toContain("use your SSH keys");
    expect(SANDBOX_AUTO_ALLOW_WARNING).toContain("without asking you first");
    expect(SANDBOX_AUTO_ALLOW_WARNING).toContain("still sandboxed");
  });

  it("warns about unavailable bwrap by source: default falls back, explicit refuses", () => {
    expect(sandboxUnavailableWarning(FULL)).toBeNull();
    const byDefault = sandboxUnavailableWarning({
      ...FULL,
      bwrapAvailable: false,
      detail: "pacman -S bubblewrap",
    });
    expect(byDefault).toContain("on by default");
    expect(byDefault).toContain("run UNSANDBOXED with a warning");
    expect(byDefault).toContain("pacman -S bubblewrap");
    const explicit = sandboxUnavailableWarning({
      ...FULL,
      source: "env",
      bwrapAvailable: false,
      detail: "pacman -S bubblewrap",
    });
    expect(explicit).toContain("turned it on explicitly");
    expect(explicit).toContain("will be refused (fail-closed)");
    expect(explicit).toContain("not running unsandboxed");
    const off = sandboxUnavailableWarning({ ...EMPTY, source: "config" });
    expect(off).toContain("off (opted out)");
    expect(off).toContain("remove the advanced-config opt-out");
  });
});
