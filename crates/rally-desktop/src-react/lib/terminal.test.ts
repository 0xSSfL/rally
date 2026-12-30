import { describe, expect, it, vi } from "vitest";

// xterm's UMD bundles assume a browser `self`; these tests cover the pure
// wire/key logic, so stub the surface modules out.
vi.mock("@xterm/xterm", () => ({ Terminal: class {} }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));

import {
  adoptableTerminals,
  controlType,
  encodeTerminalFrame,
  ephemeralCreateBody,
  ephemeralLocationQuery,
  paneNeedsReviveOnOpen,
  persistentConnectUrl,
  terminalCloseOutcome,
  terminalKeyAction,
  terminalRetryAction,
  toTerminalInfo,
} from "./terminal";

describe("encodeTerminalFrame (framed input_protocol=1)", () => {
  it("encodes input with current cols/rows big-endian", () => {
    const frame = encodeTerminalFrame(1, 132, 40, "ls\r");
    expect([...frame]).toEqual([1, 0, 132, 0, 40, ...new TextEncoder().encode("ls\r")]);
  });

  it("encodes a resize control frame with no payload", () => {
    expect([...encodeTerminalFrame(0, 80, 24)]).toEqual([0, 0, 80, 0, 24]);
  });

  it("clamps size into u16 range and never sends zero", () => {
    const frame = encodeTerminalFrame(1, 0, 99999, "x");
    expect([frame[1], frame[2], frame[3], frame[4]]).toEqual([0, 1, 0xff, 0xff]);
  });

  it("keeps multi-byte input intact", () => {
    const frame = encodeTerminalFrame(1, 80, 24, "héllo→");
    expect(new TextDecoder().decode(frame.slice(5))).toBe("héllo→");
  });
});

describe("persistentConnectUrl", () => {
  it("requests framed input and carries ticket/attachment/takeover", () => {
    const url = persistentConnectUrl("ws://127.0.0.1:4096", "pty_1", "t k", "att/1", false);
    expect(url).toBe(
      "ws://127.0.0.1:4096/api/experimental/persistent-pty/pty_1/connect" +
        "?ticket=t%20k&attachment_id=att%2F1&takeover=false&input_protocol=1",
    );
  });

  it("marks an explicit reconnect as takeover", () => {
    expect(persistentConnectUrl("ws://h", "pty_1", "t", "a", true)).toContain("takeover=true");
  });
});

describe("terminalKeyAction", () => {
  const key = (partial: Record<string, unknown>) => ({
    key: "j",
    type: "keydown",
    ...partial,
  });

  it("Ctrl/Cmd+J switches chat/terminal focus, +Shift closes the drawer", () => {
    expect(terminalKeyAction(key({ ctrlKey: true }))).toBe("toggle");
    expect(terminalKeyAction(key({ metaKey: true }))).toBe("toggle");
    expect(terminalKeyAction(key({ key: "J", ctrlKey: true, shiftKey: true }))).toBe("close-drawer");
  });

  it("multiplexer chords: new tab, splits, close pane, cycle panes", () => {
    expect(terminalKeyAction(key({ key: "T", ctrlKey: true, shiftKey: true }))).toBe("new-tab");
    expect(terminalKeyAction(key({ key: "D", ctrlKey: true, shiftKey: true }))).toBe("split-horizontal");
    expect(terminalKeyAction(key({ key: "E", metaKey: true, shiftKey: true }))).toBe("split-vertical");
    expect(terminalKeyAction(key({ key: "W", ctrlKey: true, shiftKey: true }))).toBe("close-pane");
    expect(terminalKeyAction(key({ key: "ArrowRight", ctrlKey: true, altKey: true }))).toBe("pane-next");
    expect(terminalKeyAction(key({ key: "ArrowDown", metaKey: true, altKey: true }))).toBe("pane-next");
    expect(terminalKeyAction(key({ key: "ArrowLeft", ctrlKey: true, altKey: true }))).toBe("pane-prev");
    expect(terminalKeyAction(key({ key: "ArrowUp", ctrlKey: true, altKey: true }))).toBe("pane-prev");
    // Plain Alt+arrows stays shell word navigation.
    expect(terminalKeyAction(key({ key: "ArrowLeft", altKey: true }))).toBeNull();
  });

  it("Ctrl/Cmd+Shift+C/V copy and paste the xterm selection", () => {
    expect(terminalKeyAction(key({ key: "C", ctrlKey: true, shiftKey: true }))).toBe("copy");
    expect(terminalKeyAction(key({ key: "V", metaKey: true, shiftKey: true }))).toBe("paste");
  });

  it("plain Ctrl+C copies a selection, else SIGINT; Ctrl+V stays browser paste", () => {
    // The surface handler copies only when a selection exists and lets
    // xterm deliver SIGINT otherwise (focus determines copy).
    expect(terminalKeyAction(key({ key: "c", ctrlKey: true }))).toBe("copy-or-sigint");
    expect(terminalKeyAction(key({ key: "v", ctrlKey: true }))).toBeNull();
  });

  it("ignores keyup, alt chords, and unmodified keys", () => {
    expect(terminalKeyAction(key({ ctrlKey: true, type: "keyup" }))).toBeNull();
    expect(terminalKeyAction(key({ ctrlKey: true, altKey: true }))).toBeNull(); // Ctrl+Alt+J unbound
    // Plain Ctrl+W stays shell word-delete; only Ctrl+Shift+W closes a pane.
    expect(terminalKeyAction(key({ key: "w", ctrlKey: true }))).toBeNull();
    expect(terminalKeyAction(key({}))).toBeNull();
  });

  it("Ctrl+PageUp/Down cycles terminal tabs, Alt+1..9 jumps", () => {
    expect(terminalKeyAction(key({ key: "PageDown", ctrlKey: true }))).toBe("tab-next");
    expect(terminalKeyAction(key({ key: "PageUp", ctrlKey: true }))).toBe("tab-prev");
    expect(terminalKeyAction(key({ key: "2", altKey: true }))).toBe("tab-2");
    expect(terminalKeyAction(key({ key: "0", altKey: true }))).toBeNull();
    expect(terminalKeyAction(key({ key: "PageDown" }))).toBeNull();
  });
});

describe("controlType", () => {
  it("reads the type of control JSON and ignores terminal output", () => {
    expect(controlType('{"type":"attached"}')).toBe("attached");
    expect(controlType('{"type":"replay_complete","endOffset":3}')).toBe("replay_complete");
    expect(controlType("plain output")).toBeUndefined();
    expect(controlType('{"nope":1}')).toBeUndefined();
  });
});

describe("toTerminalInfo", () => {
  it("normalises a server row and defaults missing fields", () => {
    const info = toTerminalInfo({
      id: "pty_1",
      title: "Terminal",
      status: "running",
      size: { cols: 132, rows: 40 },
      sessionID: "ses_1",
    });
    expect(info).toMatchObject({
      id: "pty_1",
      status: "running",
      size: { cols: 132, rows: 40 },
      sessionID: "ses_1",
      args: [],
    });
  });

  it("rejects rows without an id", () => {
    expect(toTerminalInfo({ title: "x" })).toBeNull();
    expect(toTerminalInfo(null)).toBeNull();
    expect(toTerminalInfo("pty_1")).toBeNull();
  });
});

describe("terminal lifecycle state machine", () => {
  it("genuine shell exit is exited state, never a dead connection-closed pane", () => {
    expect(terminalCloseOutcome(1000, "ephemeral", false)).toBe("exited");
    expect(terminalCloseOutcome(1000, "persistent", true)).toBe("exited");
    // Ephemeral 4404: this surface created the PTY, so it exited/was removed.
    expect(terminalCloseOutcome(4404, "ephemeral", false)).toBe("exited");
    expect(terminalCloseOutcome(4404, "persistent", true)).toBe("exited");
  });

  it("persistent attach refused before attached is in-use (takeover), not exited", () => {
    expect(terminalCloseOutcome(4404, "persistent", false)).toBe("in-use");
  });

  it("dropped socket / server restart retries the same PTY (scrollback replay)", () => {
    expect(terminalCloseOutcome(1006, "persistent", true)).toBe("retry");
    expect(terminalCloseOutcome(1012, "ephemeral", false)).toBe("retry");
    expect(terminalCloseOutcome(1011, "persistent", false)).toBe("retry");
  });

  it("PTY lost on server restart recreates a fresh shell once, then fails honestly", () => {
    const base = { httpStatus: 404, retriesLeft: 5, recreated: false };
    // Brief handoff-adoption window: keep retrying the same id first.
    expect(terminalRetryAction({ ...base, notFoundCount: 1 })).toBe("retry");
    expect(terminalRetryAction({ ...base, notFoundCount: 3 })).toBe("recreate");
    expect(terminalRetryAction({ ...base, notFoundCount: 3, recreated: true })).toBe("fail");
    expect(
      terminalRetryAction({ httpStatus: 404, notFoundCount: 1, retriesLeft: 0, recreated: false }),
    ).toBe("recreate");
  });

  it("definitive 4xx (bad cwd/auth) fails fast; transient failures retry then fail", () => {
    expect(
      terminalRetryAction({ httpStatus: 400, notFoundCount: 0, retriesLeft: 8, recreated: false }),
    ).toBe("fail");
    expect(
      terminalRetryAction({ httpStatus: 429, notFoundCount: 0, retriesLeft: 8, recreated: false }),
    ).toBe("retry");
    expect(
      terminalRetryAction({ httpStatus: undefined, notFoundCount: 0, retriesLeft: 1, recreated: false }),
    ).toBe("retry");
    expect(
      terminalRetryAction({ httpStatus: undefined, notFoundCount: 0, retriesLeft: 0, recreated: false }),
    ).toBe("fail");
  });

  it("reopening revives exited/error panes and never adopts exited terminals", () => {
    expect(paneNeedsReviveOnOpen("closed")).toBe(true);
    expect(paneNeedsReviveOnOpen("error")).toBe(false); // manual Reconnect only: never steal another window's PTY
    expect(paneNeedsReviveOnOpen("connected")).toBe(false);
    expect(paneNeedsReviveOnOpen("connecting")).toBe(false);
    const infos = [
      { id: "pty_1", status: "exited" as const },
      { id: "pty_2", status: "running" as const },
    ];
    expect(adoptableTerminals(infos).map((i) => i.id)).toEqual(["pty_2"]);
    expect(adoptableTerminals([infos[0]!])).toEqual([]);
  });

  it("ephemeral create uses the configured shell (no hardcoded bash) in project cwd", () => {
    expect(ephemeralCreateBody("/home/u/dotfiles")).toEqual({
      title: "Terminal",
      cwd: "/home/u/dotfiles",
    });
    expect(ephemeralCreateBody(undefined)).toEqual({ title: "Terminal" });
    expect(ephemeralCreateBody("/x")).not.toHaveProperty("command");
    expect(ephemeralCreateBody("/x")).not.toHaveProperty("env");
  });

  it("ephemeral location scope is named consistently for ownership/ticket checks", () => {
    expect(ephemeralLocationQuery("/home/u/my proj")).toBe(
      "?location[directory]=%2Fhome%2Fu%2Fmy%20proj",
    );
    expect(ephemeralLocationQuery(undefined)).toBe("");
  });
});
