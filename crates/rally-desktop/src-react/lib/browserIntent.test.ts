import { describe, expect, it } from "vitest";
import { isExplicitBrowserRequest } from "./browserIntent";

describe("isExplicitBrowserRequest", () => {
  it("matches explicit browser asks", () => {
    expect(isExplicitBrowserRequest("open google chrome and search weather in Kenitra")).toBe(true);
    expect(isExplicitBrowserRequest("search in the browser for Tauri")).toBe(true);
    expect(isExplicitBrowserRequest("use your browser to check this page")).toBe(true);
  });
  it("does not pop the panel for ordinary work", () => {
    expect(isExplicitBrowserRequest("fix the browser pane spacing")).toBe(false);
    expect(isExplicitBrowserRequest("search the codebase for Chrome")).toBe(false);
    expect(isExplicitBrowserRequest("what is the weather in Kenitra?")).toBe(false);
    expect(isExplicitBrowserRequest("don't open Chrome, just explain it")).toBe(false);
    expect(isExplicitBrowserRequest("open the file about browser security")).toBe(false);
  });
});
