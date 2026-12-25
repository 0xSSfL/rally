import { describe, expect, it, vi } from "vitest";

import { isAbortError } from "./api";
import {
  connectionBannerMessage,
  createConnectionStore,
  isUnreachableStatus,
} from "./connection";

describe("isUnreachableStatus", () => {
  it("treats only a missing response (status 0) as unreachable", () => {
    expect(isUnreachableStatus(0)).toBe(true);
    // The server answered: reachable, even when the answer is an error.
    expect(isUnreachableStatus(404)).toBe(false);
    expect(isUnreachableStatus(500)).toBe(false);
    expect(isUnreachableStatus(undefined)).toBe(false);
  });
});

describe("isAbortError", () => {
  it("recognises caller cancellation and nothing else", () => {
    expect(isAbortError({ name: "AbortError" })).toBe(true);
    expect(isAbortError(new Error("boom"))).toBe(false);
    expect(isAbortError(null)).toBe(false);
    expect(isAbortError("AbortError")).toBe(false);
  });
});

describe("connection store", () => {
  it("starts unknown, with no banner", () => {
    const store = createConnectionStore();
    expect(store.getSnapshot().status).toBe("unknown");
    expect(connectionBannerMessage(store.getSnapshot())).toBeNull();
  });

  it("goes offline on a transport failure and shows the banner", () => {
    const store = createConnectionStore();
    store.markOffline("Cannot reach rally server: TypeError", 1_000);
    const state = store.getSnapshot();
    expect(state.status).toBe("offline");
    expect(state.lastError).toContain("Cannot reach rally server");
    expect(state.consecutiveFailures).toBe(1);
    expect(connectionBannerMessage(state)).toContain("not gone");
  });

  it("does not go offline for an HTTP error: the server answered", () => {
    const store = createConnectionStore();
    store.markRequestError("Not Found", 1_000);
    const state = store.getSnapshot();
    expect(state.status).toBe("online");
    expect(state.lastError).toBe("Not Found");
    expect(connectionBannerMessage(state)).toBeNull();
  });

  it("recovers to online, clearing the error and failure count", () => {
    const store = createConnectionStore();
    store.markOffline("down", 1_000);
    store.markOffline("down again", 2_000);
    expect(store.getSnapshot().consecutiveFailures).toBe(2);
    store.markOnline(3_000);
    const state = store.getSnapshot();
    expect(state.status).toBe("online");
    expect(state.lastError).toBeNull();
    expect(state.consecutiveFailures).toBe(0);
    expect(state.lastOnlineAt).toBe(3_000);
    expect(connectionBannerMessage(state)).toBeNull();
  });

  it("notifies subscribers on transitions, not on steady-state repeats", () => {
    const store = createConnectionStore();
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);

    store.markOnline(1_000);
    store.markOnline(2_000); // steady state: silent
    expect(listener).toHaveBeenCalledTimes(1);

    store.markOffline("down", 3_000);
    store.markOffline("down", 4_000); // same outage repeated: silent
    expect(listener).toHaveBeenCalledTimes(2);
    expect(store.getSnapshot().consecutiveFailures).toBe(2);

    unsubscribe();
    store.markOnline(5_000);
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it("reset returns to unknown", () => {
    const store = createConnectionStore();
    store.markOffline("down", 1_000);
    store.reset();
    expect(store.getSnapshot().status).toBe("unknown");
    expect(store.getSnapshot().lastError).toBeNull();
  });
});
