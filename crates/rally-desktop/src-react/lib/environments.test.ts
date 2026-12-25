import { beforeEach, describe, expect, it, vi } from "vitest";

import { validateEnvironmentInput, type EnvironmentInfo } from "./api";
import {
  canCreateProjectIn,
  environmentMemoryAccess,
  environmentStatusLabel,
  environmentWorkspaceLine,
  rememberEnvironment,
  selectedEnvironment,
  setEnvironmentMemoryAccess,
} from "./environments";

const store = new Map<string, string>();
vi.stubGlobal("localStorage", {
  getItem: (key: string) => store.get(key) ?? null,
  setItem: (key: string, value: string) => store.set(key, value),
  removeItem: (key: string) => store.delete(key),
});

beforeEach(() => store.clear());

describe("validateEnvironmentInput", () => {
  it("requires a name and exactly one address", () => {
    expect(validateEnvironmentInput({ name: " ", ssh: "box" })).toMatch(/name/);
    expect(validateEnvironmentInput({ name: "box" })).toMatch(/SSH host or a server URL/);
    expect(
      validateEnvironmentInput({ name: "box", ssh: "box", url: "http://x:4096" }),
    ).toMatch(/not both/);
    expect(validateEnvironmentInput({ name: "Local", ssh: "box" })).toMatch(/reserved/);
  });

  it("rejects ssh option injection and bad urls", () => {
    expect(validateEnvironmentInput({ name: "box", ssh: "-oProxyCommand=x" })).toMatch(
      /not a valid host/,
    );
    expect(validateEnvironmentInput({ name: "box", url: "ftp://x:1" })).toMatch(/http/);
    expect(
      validateEnvironmentInput({ name: "box", url: "http://user:secret@x:4096" }),
    ).toMatch(/password field/);
    expect(
      validateEnvironmentInput({ name: "box", ssh: "box", password: "secret" }),
    ).toMatch(/only applies to a server URL/);
  });

  it("accepts a url environment with a password and an ssh alias", () => {
    expect(
      validateEnvironmentInput({ name: "scraper", url: "http://10.0.0.4:4096", password: "x" }),
    ).toBeNull();
    expect(validateEnvironmentInput({ name: "laptop", ssh: "user@laptop" })).toBeNull();
  });
});

describe("environment semantics", () => {
  const url: EnvironmentInfo = {
    id: "scraper",
    name: "scraper",
    kind: "url",
    status: "connected",
    url: "http://10.0.0.4:4096",
  };
  const ssh: EnvironmentInfo = {
    id: "laptop",
    name: "laptop",
    kind: "ssh",
    status: "unknown",
    ssh: "laptop",
  };

  it("labels workspace location and creation capability honestly", () => {
    expect(environmentWorkspaceLine(url)).toContain("Workspace on scraper");
    expect(canCreateProjectIn(url)).toBe(true);
    expect(canCreateProjectIn(ssh)).toBe(false);
    expect(environmentStatusLabel("unknown")).toBe("Not tested");
  });

  it("remembers the selected environment, defaulting to Local", () => {
    expect(selectedEnvironment()).toEqual({ id: "local", name: "Local" });
    rememberEnvironment("scraper", "scraper");
    expect(selectedEnvironment()).toEqual({ id: "scraper", name: "scraper" });
  });

  it("memory access defaults off and persists per environment", () => {
    expect(environmentMemoryAccess("scraper")).toBe(false);
    setEnvironmentMemoryAccess("scraper", true);
    expect(environmentMemoryAccess("scraper")).toBe(true);
    expect(environmentMemoryAccess("laptop")).toBe(false);
    setEnvironmentMemoryAccess("scraper", false);
    expect(environmentMemoryAccess("scraper")).toBe(false);
  });
});
