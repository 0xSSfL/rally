import { describe, expect, it } from "vitest";

import { isChatRoute } from "./chatRoute";

describe("isChatRoute", () => {
  it("shows the dock, right panel and terminal on the chat routes", () => {
    // routes/index.tsx (new-thread conversation) and
    // routes/thread.$id.tsx (open thread).
    expect(isChatRoute("/")).toBe(true);
    expect(isChatRoute("/thread/ses_abc123")).toBe(true);
    expect(isChatRoute("/thread/ses_abc123/")).toBe(true);
  });

  it("hides them on every other GUI route", () => {
    for (const pathname of [
      // Workspace pages.
      "/settings",
      "/settings/general",
      "/settings/models",
      "/usage",
      "/agents",
      "/issues",
      "/pull-requests",
      "/projects",
      "/mcp",
      "/about",
      // Redirects into Settings.
      "/models",
      "/scheduler",
      // Standalone setup/auth pages.
      "/welcome",
      "/connect",
      "/pair",
      "/guest",
      "/connect-agent",
      "/approve-agent",
    ]) {
      expect(isChatRoute(pathname), pathname).toBe(false);
    }
  });

  it("hides them on unknown or malformed paths (allowlist, not denylist)", () => {
    for (const pathname of [
      "",
      "/nope",
      "/thread",
      "/thread/",
      "/thread/ses_abc123/extra",
      "/settingsXYZ",
      "/usage/extra",
      "/THREAD/ses_abc123",
      "//",
    ]) {
      expect(isChatRoute(pathname), pathname).toBe(false);
    }
  });
});
