/**
 * Pure logic for the "Close terminal?" confirmation modal: what the dialog
 * honestly says about the terminal being closed, and what its keys do.
 *
 * Every GUI close path (tab ×, tab menu, Kill pane, the exited/error pane
 * Close buttons, Ctrl/Cmd+Shift+W) asks first — including the last
 * terminal and terminals whose shell already exited — so the wording has
 * to match the pane state instead of always claiming a process will die:
 *
 * - `connected` / `idle` (hibernated by the dormant sweep, PTY kept
 *   server-side) panes are live: closing kills their process.
 * - `connecting` panes are still starting: closing stops them.
 * - `closed` panes already exited: closing only removes the tab/pane.
 * - `error` panes could not attach here and may be live in another
 *   window; closing removes them here and deliberately does not kill
 *   that PTY (see closeTerminal in hooks/useTerminalSession.ts).
 */

export type TerminalCloseKind = "group" | "pane";
export type TerminalClosePaneStatus =
  | "idle"
  | "connecting"
  | "connected"
  | "error"
  | "closed";

export interface TerminalClosePane {
  status: TerminalClosePaneStatus;
  /** Foreground process as last reported by the server, when known. */
  foregroundProcess?: string | null;
}

export interface TerminalCloseDescription {
  title: string;
  body: string;
  /** A live or starting process will be stopped by closing. */
  running: boolean;
}

export function describeTerminalClose(input: {
  kind: TerminalCloseKind;
  label: string;
  panes: readonly TerminalClosePane[];
  /** Other panes/tabs survive this close. */
  otherTerminalsRemain: boolean;
}): TerminalCloseDescription {
  const { kind, label, panes, otherTerminalsRemain } = input;
  const live = panes.filter((pane) => pane.status === "connected" || pane.status === "idle");
  const starting = panes.filter((pane) => pane.status === "connecting");
  const exited = panes.filter((pane) => pane.status === "closed");
  const errored = panes.filter((pane) => pane.status === "error");
  const runningCount = live.length + starting.length;
  const processes = [
    ...new Set(
      live
        .map((pane) => pane.foregroundProcess?.trim())
        .filter((name): name is string => Boolean(name)),
    ),
  ];
  const processNote = processes.length > 0 ? ` (${processes.join(", ")})` : "";
  const noun = kind === "group" ? "tab" : "pane";
  const sentences: string[] = [];

  if (panes.length > 1) {
    if (runningCount > 0) {
      sentences.push(
        `“${label}” has ${panes.length} panes, ${runningCount} still running${processNote}. ` +
          `Closing the tab will kill ${runningCount === 1 ? "its process" : "their processes"}.`,
      );
    } else if (exited.length === panes.length) {
      sentences.push(
        `Every shell in “${label}” already exited. Closing just removes the tab.`,
      );
    } else {
      sentences.push(`Closing removes the “${label}” tab.`);
    }
  } else if (live.length === 1) {
    sentences.push(
      `“${label}” is still running${processNote}. Closing it will kill its process.`,
    );
  } else if (starting.length === 1) {
    sentences.push(`“${label}” is still starting. Closing it will stop it.`);
  } else if (exited.length === 1) {
    sentences.push(
      `The shell in “${label}” already exited. Closing just removes the ${noun}.`,
    );
  } else {
    sentences.push(`Closing removes the “${label}” ${noun}.`);
  }

  if (errored.length > 0) {
    sentences.push(
      errored.length === 1
        ? "A pane that couldn't connect is only removed here — a terminal attached in another window keeps running."
        : "Panes that couldn't connect are only removed here — terminals attached in another window keep running.",
    );
  }
  sentences.push(
    otherTerminalsRemain
      ? "Other terminals keep running."
      : "This is the last terminal, so the terminal panel will close too.",
  );

  return {
    title: "Close terminal?",
    body: sentences.join(" "),
    running: runningCount > 0,
  };
}

export type TerminalCloseKeyAction = "cancel" | "confirm" | "focus-next" | "focus-prev";

/**
 * Dialog keys. Cancel is the safe default: it is focused on open, Escape
 * and the backdrop cancel, and Enter only confirms when the Yes button
 * itself is focused — a stray Enter (focus lost, dialog clicked) cancels
 * instead of killing the terminal. Tab is trapped between the two buttons.
 */
export function terminalCloseKeyAction(
  event: { key: string; shiftKey?: boolean; repeat?: boolean },
  focused: "cancel" | "confirm" | null,
): TerminalCloseKeyAction | null {
  // A held Enter/Escape must not answer twice or leak into whatever
  // takes focus after the modal closes.
  if (event.repeat) return null;
  if (event.key === "Escape") return "cancel";
  if (event.key === "Tab") return event.shiftKey ? "focus-prev" : "focus-next";
  if (event.key === "Enter") return focused === "confirm" ? "confirm" : "cancel";
  return null;
}
