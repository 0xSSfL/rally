import { describe, expect, it } from "vitest";

import {
  describeTerminalClose,
  terminalCloseKeyAction,
  type TerminalClosePane,
} from "./terminalClose";

const pane = (partial: Partial<TerminalClosePane>): TerminalClosePane => ({
  status: "connected",
  foregroundProcess: null,
  ...partial,
});

describe("describeTerminalClose", () => {
  it("names the running foreground process of a live terminal", () => {
    const description = describeTerminalClose({
      kind: "group",
      label: "cargo · rally",
      panes: [pane({ foregroundProcess: "cargo" })],
      otherTerminalsRemain: true,
    });
    expect(description.title).toBe("Close terminal?");
    expect(description.running).toBe(true);
    expect(description.body).toContain("still running (cargo)");
    expect(description.body).toContain("kill its process");
    expect(description.body).toContain("Other terminals keep running.");
  });

  it("treats a hibernated (idle) pane as still running server-side", () => {
    const description = describeTerminalClose({
      kind: "pane",
      label: "zsh · project",
      panes: [pane({ status: "idle", foregroundProcess: "vim" })],
      otherTerminalsRemain: false,
    });
    expect(description.running).toBe(true);
    expect(description.body).toContain("still running (vim)");
    expect(description.body).toContain("last terminal");
  });

  it("counts running panes in a split tab and dedupes process names", () => {
    const description = describeTerminalClose({
      kind: "group",
      label: "Build",
      panes: [
        pane({ foregroundProcess: "cargo" }),
        pane({ foregroundProcess: "cargo" }),
        pane({ status: "closed" }),
      ],
      otherTerminalsRemain: true,
    });
    expect(description.body).toContain("3 panes, 2 still running (cargo)");
    expect(description.body).toContain("kill their processes");
  });

  it("does not claim a process dies when the shell already exited", () => {
    const description = describeTerminalClose({
      kind: "pane",
      label: "bash · project",
      panes: [pane({ status: "closed" })],
      otherTerminalsRemain: true,
    });
    expect(description.running).toBe(false);
    expect(description.body).toContain("already exited");
    expect(description.body).not.toContain("kill");
  });

  it("says a connecting terminal is stopped, not killed mid-run", () => {
    const description = describeTerminalClose({
      kind: "group",
      label: "Terminal 2",
      panes: [pane({ status: "connecting" })],
      otherTerminalsRemain: true,
    });
    expect(description.running).toBe(true);
    expect(description.body).toContain("still starting");
  });

  it("never promises to kill an error pane that may live in another window", () => {
    const description = describeTerminalClose({
      kind: "group",
      label: "zsh · project",
      panes: [pane({ status: "error" })],
      otherTerminalsRemain: false,
    });
    expect(description.running).toBe(false);
    expect(description.body).toContain("only removed here");
    expect(description.body).toContain("another window keeps running");
    expect(description.body).not.toContain("kill its process");
  });
});

describe("terminalCloseKeyAction", () => {
  it("Escape always cancels", () => {
    expect(terminalCloseKeyAction({ key: "Escape" }, "confirm")).toBe("cancel");
    expect(terminalCloseKeyAction({ key: "Escape" }, null)).toBe("cancel");
  });

  it("Enter confirms only from the Yes button; Cancel is the safe default", () => {
    expect(terminalCloseKeyAction({ key: "Enter" }, "confirm")).toBe("confirm");
    expect(terminalCloseKeyAction({ key: "Enter" }, "cancel")).toBe("cancel");
    expect(terminalCloseKeyAction({ key: "Enter" }, null)).toBe("cancel");
  });

  it("Tab is trapped between the two buttons", () => {
    expect(terminalCloseKeyAction({ key: "Tab" }, "cancel")).toBe("focus-next");
    expect(terminalCloseKeyAction({ key: "Tab", shiftKey: true }, "confirm")).toBe(
      "focus-prev",
    );
  });

  it("ignores key repeats so a held Enter cannot answer twice", () => {
    expect(terminalCloseKeyAction({ key: "Enter", repeat: true }, "confirm")).toBeNull();
    expect(terminalCloseKeyAction({ key: "Escape", repeat: true }, "cancel")).toBeNull();
  });

  it("leaves terminal keys alone", () => {
    // Plain Ctrl+W is shell word-delete; the modal must not reinterpret it,
    // and typing keys are not dialog actions.
    expect(terminalCloseKeyAction({ key: "w" }, "cancel")).toBeNull();
    expect(terminalCloseKeyAction({ key: "c" }, "cancel")).toBeNull();
    expect(terminalCloseKeyAction({ key: " " }, "confirm")).toBeNull();
  });
});
