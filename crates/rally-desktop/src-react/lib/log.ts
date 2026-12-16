/**
 * Forward one diagnostic line to the desktop shell's log file
 * (`~/.local/state/rally/desktop.log`).
 *
 * The webview cannot write files, and a crash or a hang leaves nothing behind
 * in the terminal, so errors are tagged with the subsystem that produced them
 * (`terminal`, `browser`, `mcp`, …) and shipped over the existing IPC bridge.
 * Outside Tauri (browser preview) this is a console-only no-op.
 */
import { invoke } from "@tauri-apps/api/core";

export type LogLevel = "error" | "warn" | "info" | "debug";
export type LogTarget =
  | "terminal"
  | "browser"
  | "mcp"
  | "panel"
  | "api"
  | "router"
  | "webview";

export function log(level: LogLevel, target: LogTarget, message: string): void {
  if (level === "error") console.error(`[${target}] ${message}`);
  else if (level === "warn") console.warn(`[${target}] ${message}`);
  void invoke("log_event", { level, message, target }).catch(() => undefined);
}

/** Install the global handlers that turn uncaught frontend failures into log
 *  lines. Returns nothing; safe to call once at startup. */
export function installErrorLogging(): void {
  window.addEventListener("error", (event) => {
    log(
      "error",
      "webview",
      `uncaught: ${event.message} at ${event.filename || "?"}:${event.lineno}:${event.colno}`,
    );
  });
  window.addEventListener("unhandledrejection", (event) => {
    const reason = event.reason;
    log(
      "error",
      "webview",
      `unhandled rejection: ${
        reason instanceof Error ? `${reason.message}\n${reason.stack ?? ""}` : String(reason)
      }`,
    );
  });
}
