import { describe, expect, it } from "vitest";

import {
  browserClearProfileAction,
  browserFindAction,
  browserFaviconUrl,
  browserHistoryTarget,
  browserHostLabel,
  browserListenerUrl,
  browserZoomAction,
  clampBrowserZoom,
  migrateStoredBrowserZoom,
  EMPTY_BROWSER_HISTORY,
  isHttpUrl,
  isLoopbackListenerAddress,
  normalizeBrowserListeners,
  normalizeBrowserUrl,
  pushBrowserHistory,
  pushUnknownBrowserHistory,
  stepBrowserZoom,
} from "./browser";

describe("normalizeBrowserUrl", () => {
  it("accepts full URLs, bare domains and localhost forms", () => {
    expect(normalizeBrowserUrl("https://example.com/a?b=1")).toBe("https://example.com/a?b=1");
    expect(normalizeBrowserUrl("example.com")).toBe("https://example.com/");
    expect(normalizeBrowserUrl("example.com/docs")).toBe("https://example.com/docs");
    expect(normalizeBrowserUrl("//example.com/x")).toBe("https://example.com/x");
    expect(normalizeBrowserUrl("localhost:3000/page")).toBe("http://localhost:3000/page");
    expect(normalizeBrowserUrl("127.0.0.1:5173")).toBe("http://127.0.0.1:5173/");
    expect(normalizeBrowserUrl("[::1]:8080/a")).toBe("http://[::1]:8080/a");
    expect(normalizeBrowserUrl("3000")).toBe("http://localhost:3000/");
    expect(normalizeBrowserUrl("  example.com  ")).toBe("https://example.com/");
  });

  it("treats a bare host:port as a host, not a scheme", () => {
    expect(normalizeBrowserUrl("example.com:8080/page")).toBe("https://example.com:8080/page");
    expect(normalizeBrowserUrl("sub.example.co.uk:8443")).toBe("https://sub.example.co.uk:8443/");
  });

  it("refuses non-web schemes, credentials and garbage with friendly errors", () => {
    for (const input of [
      "javascript:alert(1)",
      "data:text/html,hi",
      "file:///etc/passwd",
      "ftp://example.com",
      "https://user:pass@example.com",
      "example.com:notaport",
      "not a url at all",
      "http://exa mple.com",
      "99999",
      "",
      "   ",
    ]) {
      expect(() => normalizeBrowserUrl(input), input).toThrowError(
        /Enter|Use an HTTP/,
      );
    }
  });
});

describe("browser history (preview mode)", () => {
  it("back/forward walk known addresses", () => {
    let h = pushBrowserHistory(EMPTY_BROWSER_HISTORY, "https://a.test/");
    h = pushBrowserHistory(h, "https://b.test/");
    expect(browserHistoryTarget(h, "back")).toEqual({ index: 0, url: "https://a.test/" });
    expect(browserHistoryTarget(h, "forward")).toBeNull();
    h = { ...h, index: 0 };
    expect(browserHistoryTarget(h, "forward")).toEqual({ index: 1, url: "https://b.test/" });
    expect(browserHistoryTarget(h, "back")).toBeNull();
  });

  it("an unknown in-page navigation can go back but not forward again", () => {
    let h = pushBrowserHistory(EMPTY_BROWSER_HISTORY, "http://localhost:3000/");
    h = pushUnknownBrowserHistory(h); // clicked a link inside the frame
    expect(browserHistoryTarget(h, "back")).toEqual({
      index: 0,
      url: "http://localhost:3000/",
    });
    h = { ...h, index: 0 };
    expect(browserHistoryTarget(h, "forward")).toBeNull();
  });

  it("navigating after back truncates the forward entries", () => {
    let h = pushBrowserHistory(EMPTY_BROWSER_HISTORY, "https://a.test/");
    h = pushBrowserHistory(h, "https://b.test/");
    h = { ...h, index: 0 };
    h = pushBrowserHistory(h, "https://c.test/");
    expect(h.entries).toEqual(["https://a.test/", "https://c.test/"]);
    expect(browserHistoryTarget(h, "forward")).toBeNull();
  });

  it("re-opening the current address does not duplicate the entry", () => {
    const h = pushBrowserHistory(EMPTY_BROWSER_HISTORY, "https://a.test/");
    expect(pushBrowserHistory(h, "https://a.test/")).toBe(h);
  });
});

describe("labels", () => {
  it("host label and favicon come from the URL origin", () => {
    expect(browserHostLabel("http://localhost:3000/a")).toBe("localhost");
    expect(browserFaviconUrl("https://example.com/a/b")).toBe("https://example.com/favicon.ico");
    expect(browserFaviconUrl("not a url")).toBeNull();
  });
});

describe("zoom and shell actions", () => {
  it("steps through zoom levels and clamps", () => {
    expect(stepBrowserZoom(1, "in")).toBe(1.1);
    expect(stepBrowserZoom(1, "out")).toBe(0.9);
    expect(stepBrowserZoom(3, "in")).toBe(3);
    expect(stepBrowserZoom(0.5, "out")).toBe(0.5);
    expect(clampBrowserZoom(Number.NaN)).toBe(1);
    // Unset storage (Number(null) === 0) defaults to 100%, never 50%.
    expect(clampBrowserZoom(0)).toBe(1);
    expect(clampBrowserZoom(99)).toBe(3);
  });

  it("migrates the pre-fix stored 50% zoom to 100% once, then respects user choice", () => {
    expect(migrateStoredBrowserZoom(0.5, false)).toBe(1);
    expect(migrateStoredBrowserZoom(0.5, true)).toBe(0.5);
    expect(migrateStoredBrowserZoom(1.25, false)).toBe(1.25);
    expect(migrateStoredBrowserZoom(0, false)).toBe(1);
  });

  it("builds validated action strings for the shell", () => {
    expect(browserZoomAction(1.25)).toBe("zoom:1.25");
    expect(browserZoomAction(99)).toBe("zoom:3");
    expect(browserFindAction("hello")).toBe("find:hello");
    expect(browserFindAction("x".repeat(600))).toHaveLength(505);
    expect(browserClearProfileAction("work")).toBe("clear-profile:work");
  });
});

describe("local listeners (start page)", () => {
  it("validates rows, dedupes by port and puts project servers first", () => {
    const listeners = normalizeBrowserListeners(
      [
        { port: 5173, process: "vite", address: "127.0.0.1:5173", cwd: "/home/me/other" },
        { port: 3000, process: "node", address: "192.168.1.5:3000", cwd: "/home/me/repo/app" },
        { port: 3000, process: "node", address: "127.0.0.1:3000", cwd: "/home/me/repo/app" },
        { port: 8080, process: "python3", address: "[::1]:8080" },
        { port: 0, process: "bad" },
        { port: 70000, process: "bad" },
        { port: "3000", process: "bad" },
        "junk",
        null,
      ],
      "/home/me/repo",
    );
    expect(listeners.map((listener) => listener.port)).toEqual([3000, 5173, 8080]);
    expect(listeners[0]).toMatchObject({
      process: "node",
      address: "127.0.0.1:3000",
      inProject: true,
    });
    expect(listeners[1]?.inProject).toBe(false);
    expect(browserListenerUrl(listeners[0]!)).toBe("http://localhost:3000");
  });

  it("a sibling directory is not inside the project", () => {
    const listeners = normalizeBrowserListeners(
      [{ port: 3000, process: "node", cwd: "/home/me/repo2/app" }],
      "/home/me/repo",
    );
    expect(listeners[0]?.inProject).toBe(false);
    expect(normalizeBrowserListeners("nope")).toEqual([]);
    expect(normalizeBrowserListeners(null)).toEqual([]);
  });

  it("only http/https URLs may render as clickable links", () => {
    expect(isHttpUrl("https://auth.example.com/authorize")).toBe(true);
    expect(isHttpUrl("http://127.0.0.1:8080/callback")).toBe(true);
    for (const blocked of [
      "file:///etc/passwd",
      "javascript:alert(1)",
      "data:text/html,x",
      "vscode://file/etc/passwd",
      "//auth.example.com/authorize",
      "not a url",
      "",
    ]) {
      expect(isHttpUrl(blocked), blocked).toBe(false);
    }
  });

  it("loopback and wildcard binds answer on localhost", () => {
    for (const address of [undefined, "127.0.0.1:3000", "0.0.0.0:3000", "[::]:3000", "[::1]:3000"]) {
      expect(isLoopbackListenerAddress(address), address).toBe(true);
    }
    expect(isLoopbackListenerAddress("192.168.1.5:3000")).toBe(false);
  });
});
