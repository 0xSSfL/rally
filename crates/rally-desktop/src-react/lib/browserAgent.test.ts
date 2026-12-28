import { describe, expect, it, vi } from "vitest";

import {
  base64ByteLength,
  BLANK_TAB_BLOCKED_OPS,
  BROWSER_OPS,
  BrowserAgentAttach,
  browserGuestVisibility,
  browserRpcPath,
  isPathTokenSegment,
  isSensitiveBrowserKey,
  isStaleGeneration,
  mimeForDownloadName,
  parseAgentConsent,
  parsePressKey,
  scrubBrowserAgentText,
  UNSUPPORTED_OPS,
  type BrowserAgentDeps,
  type BrowserCommand,
} from "./browserAgent";

const CONNECTION = "conn-1";
const SESSION = "ses_1";

interface RpcCall {
  method: string;
  input: Record<string, unknown>;
  signal?: AbortSignal;
}

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Let queued microtasks and the client's fire-and-forget work settle. */
async function flush(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

function control(payload: Record<string, unknown>): string {
  return JSON.stringify({
    id: "evt-1",
    type: "rpc.experimental.browser.control",
    data: payload,
  });
}

function makeClient(overrides: Partial<BrowserAgentDeps> = {}) {
  const order: string[] = [];
  const calls: RpcCall[] = [];
  const statuses: Array<[string, string | undefined]> = [];
  const handlers = new Set<(raw: string) => void>();
  const attachCalls: Array<Deferred<unknown>> = [];
  const unsubscribes: Array<ReturnType<typeof vi.fn>> = [];

  const execute =
    overrides.execute ??
    vi.fn(async (_command: BrowserCommand) => ({ value: { ok: true } }));

  const deps: BrowserAgentDeps = {
    rpc: (method, input, signal) => {
      order.push(`rpc:${method}`);
      calls.push({ method, input: input as Record<string, unknown>, signal });
      if (method === "attach") {
        const pending = deferred<unknown>();
        attachCalls.push(pending);
        return pending.promise;
      }
      if (method === "command") {
        return Promise.resolve({
          output: {
            action: { type: "snapshot", tabID: "tab_1" },
            generation: 3,
            files: [],
          },
        });
      }
      return Promise.resolve({ output: null });
    },
    subscribe: (handler) => {
      order.push("subscribe");
      handlers.add(handler);
      const unsubscribe = vi.fn(() => {
        handlers.delete(handler);
      });
      unsubscribes.push(unsubscribe);
      return unsubscribe;
    },
    execute,
    getState: () => ({
      tabs: [
        {
          id: "tab_1",
          url: "https://example.com/",
          title: "Example",
          loading: false,
          canGoBack: true,
          canGoForward: false,
          generation: 3,
          loadError: null,
        },
      ],
      focusedTabID: "tab_1",
    }),
    onStatus: (status, detail) => {
      statuses.push([status, detail]);
    },
    connectionID: CONNECTION,
    ...overrides,
  };

  const client = new BrowserAgentAttach(deps);
  return {
    client,
    calls,
    order,
    statuses,
    handlers,
    attachCalls,
    unsubscribes,
    execute,
    emit: (raw: string) => {
      for (const handler of [...handlers]) handler(raw);
    },
    callsFor: (method: string) => calls.filter((call) => call.method === method),
    async attach(sessionID = SESSION) {
      client.start(sessionID);
      this.emit(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
      await flush();
    },
  };
}

describe("BrowserAgentAttach attach flow", () => {
  it("subscribes before attaching, then syncs state on `attached`", async () => {
    const h = makeClient();
    expect(h.client.status).toBe("detached");

    h.client.start(SESSION);
    expect(h.client.status).toBe("attaching");
    // The `attached` event can race the attach call, so subscribe comes first.
    expect(h.order).toEqual(["subscribe", "rpc:attach"]);
    expect(h.callsFor("attach")[0]?.input).toEqual({
      sessionID: SESSION,
      connectionID: CONNECTION,
      version: 4,
    });
    // No state before the server confirms the attachment.
    expect(h.callsFor("state")).toHaveLength(0);

    h.emit(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
    await flush();

    expect(h.client.status).toBe("attached");
    expect(h.statuses).toEqual([
      ["attaching", undefined],
      ["attached", undefined],
    ]);
    const state = h.callsFor("state");
    expect(state).toHaveLength(1);
    expect(state[0]?.input).toEqual({
      sessionID: SESSION,
      connectionID: CONNECTION,
      state: {
        tabs: [
          {
            id: "tab_1",
            url: "https://example.com/",
            title: "Example",
            loading: false,
            canGoBack: true,
            canGoForward: false,
            generation: 3,
            // loadError: null is omitted — the schema wants an optional string.
          },
        ],
        focusedTabID: "tab_1",
      },
    });
  });

  it("ignores other connections, other event types and malformed payloads", async () => {
    const h = makeClient();
    h.client.start(SESSION);

    h.emit(control({ type: "attached", connectionID: "someone-else", version: 4 }));
    h.emit(JSON.stringify({ type: "session.created", data: { sessionID: SESSION } }));
    h.emit("not json at all");
    h.emit(JSON.stringify({ type: "rpc.experimental.browser.control", data: "junk" }));
    h.emit(control({ type: "command", connectionID: "someone-else", requestID: "r1" }));
    await flush();

    expect(h.client.status).toBe("attaching");
    expect(h.callsFor("state")).toHaveLength(0);
    expect(h.callsFor("command")).toHaveLength(0);
    expect(h.execute).not.toHaveBeenCalled();
  });

  it("generates a connection ID when none is supplied", async () => {
    const h = makeClient({ connectionID: undefined });
    h.client.start(SESSION);
    const connectionID = h.callsFor("attach")[0]?.input.connectionID;
    expect(typeof connectionID).toBe("string");
    expect(connectionID).not.toBe("");

    h.emit(control({ type: "attached", connectionID, version: 4 }));
    await flush();
    expect(h.client.status).toBe("attached");
    expect(h.callsFor("state")[0]?.input.connectionID).toBe(connectionID);
  });

  it("reports `replaced` and `closed` from the attach completion", async () => {
    const replaced = makeClient();
    replaced.client.start(SESSION);
    replaced.attachCalls[0]?.resolve({ output: "replaced" });
    await flush();
    expect(replaced.client.status).toBe("replaced");
    expect(replaced.unsubscribes[0]).toHaveBeenCalledTimes(1);
    expect(replaced.handlers.size).toBe(0);

    const closed = makeClient();
    await closed.attach();
    closed.attachCalls[0]?.resolve("closed");
    await flush();
    expect(closed.client.status).toBe("detached");
    expect(closed.handlers.size).toBe(0);
  });

  it("reports attach failures as `error` with the message (retry pending)", async () => {
    const h = makeClient();
    h.client.start(SESSION);
    h.attachCalls[0]?.reject(new Error("session not found"));
    await flush();

    expect(h.client.status).toBe("error");
    expect(h.statuses).toContainEqual(["error", "session not found"]);
    expect(h.handlers.size).toBe(0);
  });

  it("restarting with a new session stops the old attachment", async () => {
    const h = makeClient();
    await h.attach("ses_old");
    const staleHandler = [...h.handlers][0]!;

    h.client.start("ses_new");
    expect(h.client.status).toBe("attaching");
    expect(h.unsubscribes[0]).toHaveBeenCalledTimes(1);
    expect(h.callsFor("attach")[0]?.signal?.aborted).toBe(true);
    expect(h.callsFor("attach")[1]?.input.sessionID).toBe("ses_new");

    // Events delivered to the old subscription and the old attach settling
    // must not disturb the new attachment.
    staleHandler(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
    h.attachCalls[0]?.resolve({ output: "closed" });
    await flush();
    expect(h.client.status).toBe("attaching");

    h.emit(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
    await flush();
    expect(h.client.status).toBe("attached");
    expect(h.callsFor("state").at(-1)?.input.sessionID).toBe("ses_new");
  });
});

describe("BrowserAgentAttach command round trip", () => {
  it("fetches, executes and answers a command with a success outcome", async () => {
    const file = { id: "file_1", name: "shot.png", mime: "image/png", data: "AA==" };
    const h = makeClient({
      execute: vi.fn(async () => ({ value: { text: "hi" }, files: [file] })),
    });
    await h.attach();

    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.callsFor("command")[0]?.input).toEqual({
      sessionID: SESSION,
      connectionID: CONNECTION,
      requestID: "r1",
    });
    expect(h.execute).toHaveBeenCalledWith(
      {
        action: { type: "snapshot", tabID: "tab_1" },
        generation: 3,
        files: [],
      },
      expect.any(AbortSignal),
    );
    expect(h.callsFor("result")[0]?.input).toEqual({
      sessionID: SESSION,
      connectionID: CONNECTION,
      requestID: "r1",
      outcome: { type: "success", result: { value: { text: "hi" }, files: [file] } },
    });
  });

  it("accepts a bare (unwrapped) command and defaults result files to []", async () => {
    const h = makeClient({
      rpc: (method, input, signal) => {
        h.calls.push({ method, input: input as Record<string, unknown>, signal });
        if (method === "attach") return new Promise(() => undefined);
        if (method === "command") {
          return Promise.resolve({ action: { type: "tabs.list" } });
        }
        return Promise.resolve(null);
      },
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.execute).toHaveBeenCalledWith(
      {
        action: { type: "tabs.list" },
        files: [],
      },
      expect.any(AbortSignal),
    );
    expect(h.callsFor("result")[0]?.input.outcome).toEqual({
      type: "success",
      result: { value: { ok: true }, files: [] },
    });
  });

  it("answers executor failures with a desktop_error outcome", async () => {
    const h = makeClient({
      execute: vi.fn(async () => {
        throw new Error("tab is gone");
      }),
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.callsFor("result")[0]?.input.outcome).toEqual({
      type: "failure",
      code: "desktop_error",
      message: "tab is gone",
    });
  });

  it("propagates typed executor failures, validating and capping code/message", async () => {
    const failures: unknown[] = [
      // The pane executor throws plain `{ code, message }` objects.
      { code: "unsupported", message: "no CDP tracing in WebKit" },
      { code: "timeout", message: "x".repeat(3000) },
      { code: "a".repeat(3000), message: "long code" },
      // Invalid code shape: fall back to desktop_error, keep the message.
      { code: "Bad-Code!", message: "still shown" },
      { code: 42, message: "numeric code" },
      // No usable code or message at all.
      { code: null, message: 42 },
      "plain string failure",
    ];
    let index = 0;
    const h = makeClient({
      execute: vi.fn(async () => {
        throw failures[index++];
      }),
    });
    await h.attach();
    for (let i = 0; i < failures.length; i++) {
      h.emit(
        control({ type: "command", connectionID: CONNECTION, requestID: `r${i + 1}` }),
      );
    }
    await flush();

    const outcomes = h.callsFor("result").map((call) => call.input.outcome);
    expect(outcomes).toEqual([
      { type: "failure", code: "unsupported", message: "no CDP tracing in WebKit" },
      { type: "failure", code: "timeout", message: "x".repeat(2048) },
      { type: "failure", code: "a".repeat(2048), message: "long code" },
      { type: "failure", code: "desktop_error", message: "still shown" },
      { type: "failure", code: "desktop_error", message: "numeric code" },
      { type: "failure", code: "desktop_error", message: "browser command failed" },
      { type: "failure", code: "desktop_error", message: "plain string failure" },
    ]);
  });

  it("answers malformed commands with a failure instead of hanging", async () => {
    const h = makeClient({
      rpc: (method, input, signal) => {
        h.calls.push({ method, input: input as Record<string, unknown>, signal });
        if (method === "attach") return new Promise(() => undefined);
        if (method === "command") return Promise.resolve({ output: { nope: true } });
        return Promise.resolve(null);
      },
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.execute).not.toHaveBeenCalled();
    expect(h.callsFor("result")[0]?.input.outcome).toMatchObject({
      type: "failure",
      code: "desktop_error",
    });
  });

  it("does not execute or answer when the command fetch fails", async () => {
    const h = makeClient({
      rpc: (method, input, signal) => {
        h.calls.push({ method, input: input as Record<string, unknown>, signal });
        if (method === "attach") return new Promise(() => undefined);
        if (method === "command") {
          return Promise.reject(new Error("request no longer available"));
        }
        return Promise.resolve(null);
      },
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.execute).not.toHaveBeenCalled();
    expect(h.callsFor("result")).toHaveLength(0);
  });

  it("dedupes the same request ID in flight and after completion", async () => {
    const gate = deferred<{ value: unknown }>();
    const h = makeClient({ execute: vi.fn(() => gate.promise) });
    await h.attach();

    const event = control({ type: "command", connectionID: CONNECTION, requestID: "r1" });
    h.emit(event);
    h.emit(event);
    await flush();
    expect(h.callsFor("command")).toHaveLength(1);
    expect(h.execute).toHaveBeenCalledTimes(1);

    gate.resolve({ value: 1 });
    await flush();
    h.emit(event);
    await flush();
    expect(h.callsFor("command")).toHaveLength(1);
    expect(h.execute).toHaveBeenCalledTimes(1);
    expect(h.callsFor("result")).toHaveLength(1);
  });

  it("suppresses the result of a cancelled request", async () => {
    const gates = [deferred<{ value: unknown }>(), deferred<{ value: unknown }>()];
    let index = 0;
    const h = makeClient({ execute: vi.fn(() => gates[index++]!.promise) });
    await h.attach();

    // Server spelling is `cancel`; `cancelled` is tolerated too.
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    h.emit(control({ type: "cancel", connectionID: CONNECTION, requestID: "r1" }));
    gates[0]?.resolve({ value: 1 });

    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r2" }));
    await flush();
    h.emit(control({ type: "cancelled", connectionID: CONNECTION, requestID: "r2" }));
    gates[1]?.resolve({ value: 2 });
    await flush();

    expect(h.execute).toHaveBeenCalledTimes(2);
    expect(h.callsFor("result")).toHaveLength(0);
  });

  it("never runs a command that was cancelled before it arrived", async () => {
    const h = makeClient();
    await h.attach();
    h.emit(control({ type: "cancel", connectionID: CONNECTION, requestID: "r1" }));
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();

    expect(h.callsFor("command")).toHaveLength(0);
    expect(h.execute).not.toHaveBeenCalled();
  });

  it("serializes commands in arrival order; a queued cancel never runs", async () => {
    const gates: Array<Deferred<{ value: unknown }>> = [];
    const h = makeClient({
      execute: vi.fn(() => {
        const gate = deferred<{ value: unknown }>();
        gates.push(gate);
        return gate.promise;
      }),
    });
    await h.attach();

    for (const requestID of ["r1", "r2", "r3"]) {
      h.emit(control({ type: "command", connectionID: CONNECTION, requestID }));
    }
    await flush();
    // Only the first command has been fetched/executed; r2/r3 wait in queue
    // instead of driving the pane concurrently.
    expect(h.callsFor("command").map((call) => call.input.requestID)).toEqual(["r1"]);
    expect(h.execute).toHaveBeenCalledTimes(1);
    expect(h.callsFor("result")).toHaveLength(0);

    // Cancel r2 while it is still queued: it must never fetch or execute,
    // and must not block r3 behind it.
    h.emit(control({ type: "cancel", connectionID: CONNECTION, requestID: "r2" }));
    gates[0]?.resolve({ value: 1 });
    await flush();
    expect(h.callsFor("command").map((call) => call.input.requestID)).toEqual([
      "r1",
      "r3",
    ]);
    expect(h.execute).toHaveBeenCalledTimes(2);
    expect(h.callsFor("result").map((call) => call.input.requestID)).toEqual(["r1"]);

    gates[1]?.resolve({ value: 3 });
    await flush();
    expect(h.callsFor("result").map((call) => call.input.requestID)).toEqual([
      "r1",
      "r3",
    ]);
    expect(h.callsFor("result").map((call) => call.input.outcome)).toEqual([
      { type: "success", result: { value: 1, files: [] } },
      { type: "success", result: { value: 3, files: [] } },
    ]);
  });

  it("runs queued commands one at a time even when one fails", async () => {
    const order: string[] = [];
    let index = 0;
    const h = makeClient({
      execute: vi.fn(async () => {
        const n = ++index;
        order.push(`start:${n}`);
        await new Promise((resolve) => setTimeout(resolve, 0));
        order.push(`end:${n}`);
        if (n === 1) throw { code: "timeout", message: "slow" };
        return { value: n };
      }),
    });
    await h.attach();
    for (const requestID of ["r1", "r2"]) {
      h.emit(control({ type: "command", connectionID: CONNECTION, requestID }));
    }
    await flush();

    expect(order).toEqual(["start:1", "end:1", "start:2", "end:2"]);
    expect(h.callsFor("result").map((call) => call.input.requestID)).toEqual([
      "r1",
      "r2",
    ]);
  });
});

describe("BrowserAgentAttach stop and syncState", () => {
  it("stop aborts, unsubscribes and suppresses in-flight results", async () => {
    const gate = deferred<{ value: unknown }>();
    const h = makeClient({ execute: vi.fn(() => gate.promise) });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(h.execute).toHaveBeenCalledTimes(1);

    h.client.stop();
    expect(h.client.status).toBe("detached");
    expect(h.callsFor("attach")[0]?.signal?.aborted).toBe(true);
    expect(h.unsubscribes[0]).toHaveBeenCalledTimes(1);
    expect(h.handlers.size).toBe(0);

    gate.resolve({ value: 1 });
    // The aborted attach rejecting afterwards is not an error.
    h.attachCalls[0]?.reject(new Error("aborted"));
    await flush();
    expect(h.callsFor("result")).toHaveLength(0);
    expect(h.client.status).toBe("detached");
    expect(h.statuses.map(([status]) => status)).not.toContain("error");
  });

  it("syncState only sends while attached", async () => {
    const h = makeClient();
    await h.client.syncState();
    h.client.start(SESSION);
    await h.client.syncState();
    expect(h.callsFor("state")).toHaveLength(0);

    h.emit(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
    await flush();
    expect(h.callsFor("state")).toHaveLength(1);

    await h.client.syncState();
    expect(h.callsFor("state")).toHaveLength(2);

    h.client.stop();
    await h.client.syncState();
    expect(h.callsFor("state")).toHaveLength(2);
  });
});

describe("browserRpcPath", () => {
  it("builds the method path and encodes the directory", () => {
    expect(browserRpcPath("attach")).toBe("/rpc/experimental.browser/attach");
    expect(browserRpcPath("tunnel.open")).toBe(
      "/rpc/experimental.browser/tunnel.open",
    );
    // The server resolves location from `?location[directory]=` (or the
    // `x-opencode-directory` header); a bare `?directory=` is ignored, so
    // the key is literal and only the value is percent-encoded.
    expect(browserRpcPath("state", "/home/me/my project")).toBe(
      "/rpc/experimental.browser/state?location[directory]=%2Fhome%2Fme%2Fmy%20project",
    );
    expect(browserRpcPath("attach", "/tmp/a&b=c?d#e")).toBe(
      "/rpc/experimental.browser/attach?location[directory]=%2Ftmp%2Fa%26b%3Dc%3Fd%23e",
    );
    expect(browserRpcPath("state", "")).toBe("/rpc/experimental.browser/state");
  });
});

describe("operation catalog", () => {
  it("lists all 46 operations exactly once", () => {
    expect(BROWSER_OPS).toHaveLength(46);
    expect(new Set(BROWSER_OPS).size).toBe(46);
    expect(BROWSER_OPS).toContain("inspect");
    expect(BROWSER_OPS).toContain("tabs.list");
    expect(BROWSER_OPS).toContain("lighthouse");
  });

  it("only marks real operations unsupported, each with a reason", () => {
    for (const [op, reason] of Object.entries(UNSUPPORTED_OPS)) {
      expect(BROWSER_OPS, op).toContain(op);
      expect(reason.length, op).toBeGreaterThan(0);
    }
    for (const op of [
      "trace.start",
      "trace.stop",
      "trace.analyze",
      "cpu.start",
      "cpu.stop",
      "cpu.analyze",
      "heap.snapshot",
      "heap.summary",
      "heap.query",
      "heap.object",
      "heap.compare",
      "lighthouse",
      "dialog",
    ]) {
      expect(UNSUPPORTED_OPS[op], op).toBeTruthy();
    }
    expect(UNSUPPORTED_OPS.evaluate).toContain("agent code execution disabled");
    // Partially possible operations stay supported for the executor.
    expect(UNSUPPORTED_OPS["network.list"]).toBeUndefined();
    expect(UNSUPPORTED_OPS.snapshot).toBeUndefined();
    expect(UNSUPPORTED_OPS.screenshot).toBeUndefined();
  });
});

describe("default-on agent browser", () => {
  it("attaches by default and migrates every legacy stored value", () => {
    for (const stored of [null, undefined, "", "off", "true", "on", "on-background-v2"]) {
      expect(parseAgentConsent(stored)).toBe(true);
    }
  });
});

describe("scrubBrowserAgentText", () => {
  it("redacts session/sid/signature/credential query values, keeps shape", () => {
    const url =
      "https://example.com/cb?session=abc123&sid=def456&signature=ghi789" +
      "&credential=jkl&api_key=mno&next=/home&author=ada&monkey=see";
    const scrubbed = scrubBrowserAgentText(url);
    for (const secret of ["abc123", "def456", "ghi789", "jkl", "mno"]) {
      expect(scrubbed).not.toContain(secret);
    }
    expect(scrubbed).toContain("session=[redacted]");
    expect(scrubbed).toContain("next=/home");
    expect(scrubbed).toContain("author=ada");
    expect(scrubbed).toContain("monkey=see");
  });

  it("redacts Bearer/Basic, JWTs, token prefixes and key=value pairs", () => {
    const text =
      "Authorization: Bearer abcDEF1234567890token and Basic dXNlcjpwYXNz " +
      "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart " +
      "key sk-ant-abcdefghijklmnopqrstuv session: hunter2value sid=xyz987";
    const scrubbed = scrubBrowserAgentText(text);
    for (const secret of [
      "abcDEF1234567890token",
      "dXNlcjpwYXNz",
      "eyJhbGciOiJIUzI1NiJ9",
      "sk-ant-abcdefghijklmnopqrstuv",
      "hunter2value",
      "xyz987",
    ]) {
      expect(scrubbed).not.toContain(secret);
    }
    expect(scrubbed).toContain("Bearer [redacted]");
  });

  it("redacts token-like path segments but not slugs", () => {
    const token = "Ab3dEf6hIj9kLm2nOp5qRs8tUv";
    expect(scrubBrowserAgentText(`https://x.test/reset/${token}/done`)).toBe(
      "https://x.test/reset/[redacted]/done",
    );
    const slug = "https://x.test/my-very-long-article-title-2026";
    expect(scrubBrowserAgentText(slug)).toBe(slug);
    expect(isPathTokenSegment("g".repeat(32))).toBe(false); // no digits
    expect(isPathTokenSegment("0123456789abcdef0123456789abcdef")).toBe(true);
  });

  it("classifies sensitive keys segment-aware", () => {
    for (const key of ["session", "sessionId", "sid", "x-sig", "signature", "credential", "csrfToken", "apiKey", "auth", "otp_code"]) {
      expect(isSensitiveBrowserKey(key), key).toBe(true);
    }
    for (const key of ["author", "monkey", "keyboard", "next", "page"]) {
      expect(isSensitiveBrowserKey(key), key).toBe(false);
    }
  });
});

describe("generation and blank guards", () => {
  it("blocks back/forward/reload/stop on a blank tab", () => {
    for (const op of ["back", "forward", "reload", "stop", "snapshot", "click", "inspect"]) {
      expect(BLANK_TAB_BLOCKED_OPS.has(op), op).toBe(true);
    }
    expect(BLANK_TAB_BLOCKED_OPS.has("navigate")).toBe(false);
    expect(BLANK_TAB_BLOCKED_OPS.has("tabs.list")).toBe(false);
  });

  it("guards ref/mutating ops on stale generation, exempts reads", () => {
    expect(isStaleGeneration("click", 3, 4)).toBe(true);
    expect(isStaleGeneration("fill", 3, 4)).toBe(true);
    expect(isStaleGeneration("back", 3, 4)).toBe(true);
    expect(isStaleGeneration("click", 4, 4)).toBe(false);
    expect(isStaleGeneration("click", undefined, 4)).toBe(false);
    expect(isStaleGeneration("snapshot", 3, 4)).toBe(false);
    expect(isStaleGeneration("navigate", 3, 4)).toBe(false);
    expect(isStaleGeneration("console", 3, 4)).toBe(false);
    // inspect consumes a ref / verifies the seen page: guarded.
    expect(isStaleGeneration("inspect", 3, 4)).toBe(true);
  });
});

describe("parsePressKey", () => {
  it("parses named keys, characters and chords", () => {
    expect(parsePressKey("Enter")).toEqual({ key: "Enter", modifiers: [] });
    expect(parsePressKey("a")).toEqual({ key: "a", modifiers: [] });
    expect(parsePressKey("Control+A")).toEqual({ key: "A", modifiers: ["Control"] });
    expect(parsePressKey("shift+tab")).toEqual({ key: "Tab", modifiers: ["Shift"] });
    expect(parsePressKey("Meta+Shift+P")).toEqual({
      key: "P",
      modifiers: ["Meta", "Shift"],
    });
  });

  it("rejects unknown modifiers and keys instead of faking them", () => {
    expect(parsePressKey("")).toBeNull();
    expect(parsePressKey("Hyper+A")).toBeNull();
    expect(parsePressKey("Banana")).toBeNull();
    expect(parsePressKey("Control+")).toBeNull();
    expect(parsePressKey(42)).toBeNull();
  });
});

describe("file helpers", () => {
  it("computes exact base64 byte length", () => {
    expect(base64ByteLength("")).toBe(0);
    expect(base64ByteLength("Zg==")).toBe(1);
    expect(base64ByteLength("Zm8=")).toBe(2);
    expect(base64ByteLength("Zm9v")).toBe(3);
  });

  it("infers download mime from the name", () => {
    expect(mimeForDownloadName("report.PDF")).toBe("application/pdf");
    expect(mimeForDownloadName("photo.png")).toBe("image/png");
    expect(mimeForDownloadName("archive.bin")).toBe("application/octet-stream");
    expect(mimeForDownloadName("noextension")).toBe("application/octet-stream");
  });
});

describe("BrowserAgentAttach retry with backoff", () => {
  function manualTimers() {
    const pending: Array<{ callback: () => void; delayMs: number }> = [];
    return {
      pending,
      scheduleTimeout: (callback: () => void, delayMs: number) => {
        const entry = { callback, delayMs };
        pending.push(entry);
        return entry;
      },
      clearScheduledTimeout: (handle: unknown) => {
        const index = pending.indexOf(handle as (typeof pending)[number]);
        if (index >= 0) pending.splice(index, 1);
      },
      fireNext() {
        const entry = pending.shift();
        entry?.callback();
        return entry?.delayMs;
      },
    };
  }

  it("retries a failed attach with growing backoff until it attaches", async () => {
    const timers = manualTimers();
    const h = makeClient({
      retryDelaysMs: [100, 200, 400],
      attachTimeoutMs: 0,
      scheduleTimeout: timers.scheduleTimeout,
      clearScheduledTimeout: timers.clearScheduledTimeout,
    });
    h.client.start(SESSION);
    h.attachCalls[0]?.reject(new Error("server not ready"));
    await flush();
    expect(h.client.status).toBe("error");
    expect(timers.pending.map((entry) => entry.delayMs)).toEqual([100]);

    expect(timers.fireNext()).toBe(100);
    expect(h.client.status).toBe("attaching");
    expect(h.callsFor("attach")).toHaveLength(2);
    h.attachCalls[1]?.reject(new Error("still not ready"));
    await flush();
    expect(timers.pending.map((entry) => entry.delayMs)).toEqual([200]);

    timers.fireNext();
    h.emit(control({ type: "attached", connectionID: CONNECTION, version: 4 }));
    await flush();
    expect(h.client.status).toBe("attached");
    expect(timers.pending).toHaveLength(0);
  });

  it("stop cancels a pending retry", async () => {
    const timers = manualTimers();
    const h = makeClient({
      retryDelaysMs: [100],
      attachTimeoutMs: 0,
      scheduleTimeout: timers.scheduleTimeout,
      clearScheduledTimeout: timers.clearScheduledTimeout,
    });
    h.client.start(SESSION);
    h.attachCalls[0]?.reject(new Error("down"));
    await flush();
    expect(timers.pending).toHaveLength(1);
    h.client.stop();
    expect(timers.pending).toHaveLength(0);
    expect(h.client.status).toBe("detached");
  });

  it("does not retry replaced/closed attachments", async () => {
    const timers = manualTimers();
    const h = makeClient({
      retryDelaysMs: [100],
      attachTimeoutMs: 0,
      scheduleTimeout: timers.scheduleTimeout,
      clearScheduledTimeout: timers.clearScheduledTimeout,
    });
    h.client.start(SESSION);
    h.attachCalls[0]?.resolve({ output: "replaced" });
    await flush();
    expect(h.client.status).toBe("replaced");
    expect(timers.pending).toHaveLength(0);
    expect(h.callsFor("attach")).toHaveLength(1);
  });

  it("aborts and retries an attach that never confirms", async () => {
    const timers = manualTimers();
    const h = makeClient({
      retryDelaysMs: [50],
      attachTimeoutMs: 1000,
      scheduleTimeout: timers.scheduleTimeout,
      clearScheduledTimeout: timers.clearScheduledTimeout,
    });
    h.client.start(SESSION);
    expect(timers.pending.map((entry) => entry.delayMs)).toEqual([1000]);
    timers.fireNext(); // attach timeout
    await flush();
    expect(h.client.status).toBe("error");
    expect(h.callsFor("attach")[0]?.signal?.aborted).toBe(true);
    expect(timers.pending.map((entry) => entry.delayMs)).toEqual([50]);
    timers.fireNext();
    expect(h.callsFor("attach")).toHaveLength(2);
  });
});

describe("BrowserAgentAttach in-flight cancellation", () => {
  it("aborts the executor signal on stop (session switch) and on cancel", async () => {
    const signals: AbortSignal[] = [];
    const gates = [deferred<{ value: unknown }>(), deferred<{ value: unknown }>()];
    let index = 0;
    const h = makeClient({
      execute: vi.fn((_command: BrowserCommand, signal?: AbortSignal) => {
        if (signal) signals.push(signal);
        return gates[index++]!.promise;
      }),
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(signals[0]?.aborted).toBe(false);
    // Session switch = stop + start in the pane; the old command's
    // executor must stop between steps, not run to completion.
    h.client.stop();
    expect(signals[0]?.aborted).toBe(true);
    gates[0]?.resolve({ value: 1 });
    await flush();
    expect(h.callsFor("result")).toHaveLength(0);

    await h.attach("ses_new");
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r2" }));
    await flush();
    h.emit(control({ type: "cancel", connectionID: CONNECTION, requestID: "r2" }));
    expect(signals[1]?.aborted).toBe(true);
    gates[1]?.resolve({ value: 2 });
    await flush();
    expect(h.callsFor("result")).toHaveLength(0);
  });
});


describe("browserGuestVisibility (agent isolation)", () => {
  it("agent navigation in background never reveals the agent tab or hides the user's", () => {
    expect(
      browserGuestVisibility({ panelVisible: true, viewingAgent: false, agentOpen: true }),
    ).toEqual({ userVisible: true, agentVisible: false });
  });
  it("hidden panel hides both guests without closing either", () => {
    expect(
      browserGuestVisibility({ panelVisible: false, viewingAgent: true, agentOpen: true }),
    ).toEqual({ userVisible: false, agentVisible: false });
  });
  it("only explicit reveal shows the agent tab instead of the user's", () => {
    expect(
      browserGuestVisibility({ panelVisible: true, viewingAgent: true, agentOpen: true }),
    ).toEqual({ userVisible: false, agentVisible: true });
    expect(
      browserGuestVisibility({ panelVisible: true, viewingAgent: true, agentOpen: false }),
    ).toEqual({ userVisible: true, agentVisible: false });
  });
});

describe("BrowserAgentAttach ledger observer", () => {
  it("emits a whitelisted observation; fill text never reaches it", async () => {
    const observations: unknown[] = [];
    const h = makeClient({
      rpc: (method: string) => {
        if (method === "attach") return new Promise(() => {});
        if (method === "command") {
          return Promise.resolve({
            output: {
              action: { type: "fill", tabID: "tab_1", ref: "e6", text: "hunter2-secret" },
              generation: 3,
              files: [],
            },
          });
        }
        return Promise.resolve({ output: null });
      },
      execute: async () => ({ value: { changed: ['[ref=e6] textbox "Name" (filled)'], removed: 0 } }),
      onLedgerEntry: (observation) => observations.push(observation),
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(observations).toHaveLength(1);
    expect(observations[0]).toMatchObject({
      op: "fill",
      source: "codemode",
      ref: "e6",
      beforeUrl: "https://example.com/",
      outcome: { type: "success" },
    });
    expect(JSON.stringify(observations[0])).not.toContain("hunter2-secret");
    expect(h.callsFor("result")).toHaveLength(0); // rpc override does not record
  });

  it("a throwing observer does not break the round trip", async () => {
    const h = makeClient({
      onLedgerEntry: () => {
        throw new Error("observer boom");
      },
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(h.callsFor("result")).toHaveLength(1);
  });

  it("a throwing getState does not break the round trip or the observation", async () => {
    const observations: unknown[] = [];
    let failState = false;
    const h = makeClient({
      getState: () => {
        if (failState) throw new Error("state boom");
        return {
          tabs: [
            {
              id: "tab_1",
              url: "https://example.com/",
              title: "Example",
              loading: false,
              canGoBack: true,
              canGoForward: false,
              generation: 3,
              loadError: null,
            },
          ],
          focusedTabID: "tab_1",
        };
      },
      onLedgerEntry: (observation) => observations.push(observation),
    });
    await h.attach();
    failState = true; // attach-time state sync already succeeded
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(h.callsFor("result")).toHaveLength(1);
    expect(observations).toHaveLength(1);
    expect(observations[0]).toMatchObject({ op: "snapshot" });
    expect(observations[0]).not.toHaveProperty("beforeUrl");
    expect(observations[0]).not.toHaveProperty("afterUrl");
  });

  it("without a ledger hook, commands never read getState for the ledger", async () => {
    let stateCalls = 0;
    const h = makeClient({
      getState: () => {
        stateCalls++;
        return { tabs: [], focusedTabID: null };
      },
    });
    await h.attach();
    stateCalls = 0; // ignore the attach-time state sync
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(h.callsFor("result")).toHaveLength(1);
    expect(stateCalls).toBe(0);
  });

  it("passes inline result files as a byte count only, never the data", async () => {
    const observations: unknown[] = [];
    const h = makeClient({
      execute: async () => ({
        value: { ok: true },
        files: [
          {
            id: "f1",
            name: "shot.png",
            mime: "image/png",
            data: "file-data-secret",
          },
        ],
      }),
      onLedgerEntry: (observation) => observations.push(observation),
    });
    await h.attach();
    h.emit(control({ type: "command", connectionID: CONNECTION, requestID: "r1" }));
    await flush();
    expect(observations).toHaveLength(1);
    expect(observations[0]).toMatchObject({
      resultFileBytes: "file-data-secret".length,
    });
    expect(JSON.stringify(observations[0])).not.toContain("file-data-secret");
  });
});
