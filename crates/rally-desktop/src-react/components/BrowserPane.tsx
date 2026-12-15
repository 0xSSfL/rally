/**
 * Browser pane, docked in the right column.
 *
 * In the desktop app the page is a native child webview owned by the Rust
 * shell (`browser_open` / `browser_bounds` / `browser_action` / `browser_close`),
 * exactly like the reference app: the pane only measures a rectangle, and the
 * guest renders over it. That is what lets ordinary sites (which refuse
 * framing) load. In a plain browser preview there is no native guest, so a
 * same-layout <iframe> stands in for it. Local server discovery talks to the
 * desktop shell and degrades inline when it is not available.
 */
import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";

import { activeProjectDirectory } from "../lib/api";
import { useActiveSession } from "../lib/activeSession";
import { log } from "../lib/log";
import { Icon, type IconName } from "./icons";
import "./browser.css";

/** One row from the `browser_listeners` command. */
interface BrowserListener {
  port: number;
  process: string;
  address?: string;
  cwd?: string;
}

/** Toolbar state emitted by the shell as `browser-state`. */
interface BrowserStatus {
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  picking: boolean;
}

/** Rectangle of the guest in CSS pixels, relative to the window viewport. */
interface BrowserBounds {
  x: number;
  y: number;
  width: number;
  height: number;
  viewport: { width: number; height: number };
}

/** True inside the Tauri shell; the native browser guest only exists there. */
const NATIVE = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const NO_LISTENERS = "No local servers found.";
const LISTENERS_UNAVAILABLE = "Local servers can only be listed in the rally desktop app.";
const EMBED_HINT =
  "Pages that refuse embedding stay blank here - open the address in your browser.";

function listenerError(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error);
  return /__TAURI|TAURI_INTERNALS/i.test(text) ? LISTENERS_UNAVAILABLE : text;
}

/** Last path segment, so `/home/me/work/rally` reads as `rally`. */
function projectName(path: string | undefined): string {
  if (!path) return "";
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).pop() ?? "";
}

/**
 * Accept a full URL, a bare hostname or a localhost port and return a
 * normalized HTTP(S) address. Same rules as the Rust `normalize_url`.
 */
export function normalizeBrowserUrl(input: string): string {
  const value = input.trim();
  if (!value || value.length > 8192) {
    throw new Error("Enter a website address or localhost port.");
  }
  const candidate = /^\d{2,5}$/.test(value)
    ? `http://localhost:${value}`
    : /^[a-z][a-z\d+.-]*:\/\//i.test(value)
      ? value
      : /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])(?::\d+)?(?:[/?#]|$)/i.test(value)
        ? `http://${value}`
        : /^[a-z][a-z\d+.-]*:/i.test(value)
          ? value
          : `https://${value}`;
  const url = new URL(candidate);
  if (!["http:", "https:"].includes(url.protocol) || !url.hostname || url.username || url.password) {
    throw new Error("Use an HTTP or HTTPS address without embedded credentials.");
  }
  return url.href;
}

/** A listening port is local unless its address is bound to a remote interface. */
function isReachable(address?: string): boolean {
  if (!address) return true;
  const host =
    address
      .replace(/^\w+:\/\//, "")
      .replace(/^\[|\](?=:)/g, "")
      .split(":")[0]
      ?.toLowerCase() ?? "";
  return (
    host === "" ||
    host === "localhost" ||
    host === "0.0.0.0" ||
    host === "::" ||
    host === "::1" ||
    host.startsWith("127.")
  );
}

function ToolButton({
  icon,
  label,
  disabled = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-muted"
    >
      <Icon name={icon} className="size-3.5" />
    </button>
  );
}

export function BrowserPane() {
  const [address, setAddress] = useState("");
  const [url, setUrl] = useState("");
  const [loading, setLoading] = useState(false);
  const [historyBlocked, setHistoryBlocked] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  const [notice, setNotice] = useState("");
  const [listeners, setListeners] = useState<BrowserListener[]>([]);
  const [listenersLoading, setListenersLoading] = useState(false);
  const [listenersError, setListenersError] = useState("");
  const [status, setStatus] = useState<BrowserStatus | null>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const addressRef = useRef<HTMLInputElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const activeSession = useActiveSession();
  // The list is scoped to the open project: its dev servers, not the machine's
  // system daemons. Resolved once per session change.
  const [projectDirectory, setProjectDirectory] = useState<string | undefined>(
    activeSession?.location?.directory,
  );

  useEffect(() => {
    if (activeSession?.location?.directory) {
      setProjectDirectory(activeSession.location.directory);
      return;
    }
    let cancelled = false;
    void Promise.resolve(activeProjectDirectory()).then((resolved) => {
      if (!cancelled) setProjectDirectory(resolved);
    });
    return () => {
      cancelled = true;
    };
  }, [activeSession?.location?.directory]);

  function report(error: unknown) {
    const message = error instanceof Error ? error.message : String(error);
    log("error", "browser", message);
    setNotice(message);
  }

  // One discovery per mount and per refresh click; no idle polling.
  const loadListeners = useCallback(async () => {
    setListenersLoading(true);
    setListenersError("");
    try {
      const found = await invoke<BrowserListener[]>("browser_listeners", {
        directory: projectDirectory ?? null,
      });
      setListeners(found);
    } catch (error) {
      setListeners([]);
      setListenersError(listenerError(error));
    } finally {
      setListenersLoading(false);
    }
  }, [projectDirectory]);

  useEffect(() => {
    void loadListeners();
  }, [loadListeners]);

  // The native guest reports navigation and loading changes as events. The
  // import stays lazy so a browser preview never loads the Tauri event code.
  useEffect(() => {
    if (!NATIVE) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<BrowserStatus>("browser-state", (event) => setStatus(event.payload)),
      )
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // The guest is a native overlay, so it only knows the rectangle the pane
  // sends it. Re-send on every layout change of the content box (panel resize,
  // window resize, zoom).
  const measure = useCallback((): BrowserBounds | null => {
    const rect = contentRef.current?.getBoundingClientRect();
    if (!rect || rect.width < 1 || rect.height < 1) return null;
    return {
      x: rect.left,
      y: rect.top,
      width: rect.width,
      height: rect.height,
      viewport: { width: window.innerWidth, height: window.innerHeight },
    };
  }, []);

  const syncBounds = useCallback(() => {
    if (!NATIVE || !url) return;
    const bounds = measure();
    if (!bounds) return;
    void invoke("browser_bounds", { bounds, visible: true }).catch(() => undefined);
  }, [url, measure]);

  useEffect(() => {
    if (!NATIVE) return;
    const node = contentRef.current;
    if (!node) return;
    const observer = new ResizeObserver(() => syncBounds());
    observer.observe(node);
    window.addEventListener("resize", syncBounds);
    syncBounds();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", syncBounds);
    };
  }, [syncBounds]);

  // Closing the pane (or switching tabs) destroys the guest; it must not
  // outlive its rectangle.
  useEffect(() => {
    if (!NATIVE) return;
    return () => {
      void invoke("browser_close").catch(() => undefined);
    };
  }, []);

  // The address bar follows real navigations unless the user is typing in it.
  useEffect(() => {
    if (!status?.url) return;
    if (document.activeElement === addressRef.current) return;
    setAddress(status.url);
  }, [status?.url]);

  const navigate = (input: string) => {
    let next: string;
    try {
      next = normalizeBrowserUrl(input);
    } catch (error) {
      report(error);
      return;
    }
    setNotice("");
    setAddress(next);
    setHistoryBlocked(false);
    addressRef.current?.blur();
    setLoading(true);
    if (NATIVE) {
      const bounds = measure();
      if (!bounds) {
        setLoading(false);
        report("Open the browser panel first.");
        return;
      }
      void invoke<BrowserStatus>("browser_open", { url: next, bounds })
        .then((opened) => {
          setStatus(opened);
          setUrl(next);
          setLoading(false);
        })
        .catch((error) => {
          setLoading(false);
          report(error);
        });
      return;
    }
    if (next === url) {
      // Re-submitting the same address: remount the frame to load it again.
      setReloadKey((key) => key + 1);
    } else {
      setUrl(next);
    }
  };

  const nativeAction = (action: "back" | "forward" | "reload") => {
    if (!NATIVE) return false;
    void invoke("browser_action", { action }).catch(report);
    return true;
  };

  const reload = useCallback(() => {
    if (nativeAction("reload")) return;
    setLoading(true);
    const win = frameRef.current?.contentWindow;
    if (win) {
      try {
        win.location.reload();
        return;
      } catch {
        // Cross-origin: the frame's location is off limits; remount instead.
      }
    }
    setReloadKey((key) => key + 1);
  }, []);

  const act = (action: "back" | "forward") => {
    setNotice("");
    if (nativeAction(action)) return;
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    try {
      if (action === "back") win.history.back();
      else win.history.forward();
    } catch {
      // Cross-origin history is not reachable; disable the controls instead.
      setHistoryBlocked(true);
    }
  };

  const canGoBack = NATIVE ? Boolean(status?.canGoBack) : Boolean(url) && !historyBlocked;
  const canGoForward = NATIVE ? Boolean(status?.canGoForward) : Boolean(url) && !historyBlocked;
  const busy = NATIVE ? Boolean(status?.loading) || loading : loading;

  return (
    <div
      className={`browser-pane flex min-h-0 flex-1 flex-col ${busy ? "browser-loading" : ""}`}
    >
      <div className="browser-toolbar flex shrink-0 items-center gap-1 border-b border-border px-2 py-1.5">
        <ToolButton
          icon="arrowLeft"
          label="Go back"
          disabled={!canGoBack}
          onClick={() => act("back")}
        />
        <ToolButton
          icon="arrowRight"
          label="Go forward"
          disabled={!canGoForward}
          onClick={() => act("forward")}
        />
        <ToolButton icon="refresh" label="Reload page" disabled={!url} onClick={reload} />
        <form
          className="browser-address mx-1 flex h-8 min-w-0 flex-1 items-center gap-1.5 rounded-md border border-border bg-raised px-2.5 focus-within:border-accent/60"
          onSubmit={(event) => {
            event.preventDefault();
            navigate(address);
          }}
        >
          <Icon name="globe" className="size-3.5 shrink-0 text-muted" />
          <input
            ref={addressRef}
            aria-label="Browser URL"
            placeholder="Enter URL or localhost port"
            autoComplete="off"
            spellCheck={false}
            inputMode="url"
            value={address}
            onChange={(event) => setAddress(event.target.value)}
            className="min-w-0 flex-1 bg-transparent text-13 text-foreground outline-none placeholder:text-muted"
          />
          <button
            type="submit"
            aria-label="Open URL"
            title="Open URL"
            className="grid size-5 shrink-0 place-items-center rounded-sm text-muted outline-none hover:text-foreground"
          >
            <Icon name="arrowRight" className="size-3.5" />
          </button>
        </form>
      </div>
      {url && !NATIVE && <p className="shrink-0 px-3 py-1 text-11 text-muted">{EMBED_HINT}</p>}
      <div ref={contentRef} className="relative min-h-0 flex-1 overflow-hidden">
        {url ? (
          NATIVE ? (
            // The page is the native guest, positioned over this box by the
            // shell; the box only measures where it goes.
            <div
              aria-label={status?.title || url}
              className="h-full w-full bg-white"
            />
          ) : (
            <iframe
              key={reloadKey}
              ref={frameRef}
              src={url}
              title={url}
              onLoad={() => setLoading(false)}
              className="w-full h-full border-0 bg-white"
            />
          )
        ) : (
          <section className="absolute inset-0 flex flex-col overflow-y-auto p-3">
            <div className="flex items-center justify-between px-1 pb-2">
              <h2 className="min-w-0 truncate text-12 font-medium text-muted">
                Local servers
                {projectName(projectDirectory) && (
                  <span className="ml-1.5 text-3xs font-normal text-muted/70">
                    {projectName(projectDirectory)}
                  </span>
                )}
              </h2>
              <button
                type="button"
                aria-label="Refresh local servers"
                title="Refresh local servers"
                disabled={listenersLoading}
                onClick={() => void loadListeners()}
                className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-40"
              >
                <Icon
                  name="refresh"
                  className={`size-3.5 ${listenersLoading ? "animate-spin" : ""}`}
                />
              </button>
            </div>
            <div className="flex flex-col overflow-hidden rounded-xl border border-border bg-canvas/40">
              {listeners.length ? (
                listeners.map((listener, index) => (
                  <button
                    key={`${listener.port}-${listener.process}-${index}`}
                    type="button"
                    title={listener.cwd ?? listener.address}
                    onClick={() => navigate(`http://localhost:${listener.port}`)}
                    className="group flex w-full items-center gap-2.5 border-b border-border/50 px-2.5 py-2 text-left outline-none last:border-b-0 hover:bg-raised"
                  >
                    <span className="grid size-6 shrink-0 place-items-center rounded-md bg-raised text-muted group-hover:text-foreground">
                      <Icon name="terminal" className="size-3.5" />
                    </span>
                    <span className="flex min-w-0 flex-1 flex-col">
                      <span className="truncate text-13 font-medium text-foreground">
                        {listener.process || "Local server"}
                      </span>
                      <span className="truncate font-mono text-11 text-muted">
                        localhost:{listener.port}
                      </span>
                    </span>
                    {isReachable(listener.address) && (
                      <span
                        aria-label="Listening"
                        title="Listening"
                        className="size-1.5 shrink-0 rounded-full bg-success"
                      />
                    )}
                    <Icon name="chevronRight" className="size-3.5 shrink-0 text-muted" />
                  </button>
                ))
              ) : (
                <p className="px-2 py-6 text-center text-11 text-muted">
                  {listenersLoading ? "Looking for local servers…" : NO_LISTENERS}
                  {listenersError && <span className="mt-1 block">{listenersError}</span>}
                </p>
              )}
            </div>
            <p className="mt-auto px-1 pt-3 text-11 text-muted">
              Only servers started from this project are shown. Open one, or enter
              any website above.
            </p>
          </section>
        )}
        {notice && (
          <p
            role="status"
            className="absolute inset-x-3 top-3 rounded-md border border-border bg-surface/90 px-3 py-2 text-11 text-muted"
          >
            {notice}
          </p>
        )}
      </div>
    </div>
  );
}
