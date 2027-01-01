/**
 * Centered workspace-trust modal: opening a workspace whose own
 * project configuration carries executable/loosening definitions
 * (local MCP commands, plugins, skills, permission `allow`, sandbox
 * opt-out, …) asks before any of it can run — the GUI counterpart of
 * the CLI `rally trust` prompt, which the desktop previously skipped
 * silently (definitions were held with no explanation and no way to
 * grant from the GUI).
 *
 * Consequential-flow rules (design skill): centered modal, explicit
 * choice, no backdrop-click dismissal. Escape = "Continue
 * restricted" (the safe default, remembered for this fingerprint in
 * this session). Held details render as inert text — they are
 * config-controlled strings, already secret-masked server-side, and
 * must never become markup, links, or commands here.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import { ApiError } from "../lib/api";
import { useFocusTrap } from "../lib/useFocusTrap";
import {
  getWorkspaceTrust,
  grantWorkspaceTrust,
  heldKindLabel,
  rememberRestrictedContinue,
  restrictedContinueRemembered,
  WORKSPACE_TRUST_CHANGED_EVENT,
  type WorkspaceTrustChangedDetail,
  type WorkspaceTrustState,
} from "../lib/workspaceTrust";
import { Icon } from "./icons";
import { Button } from "./ui";
import { showLocalToast } from "./Notifications";

export function WorkspaceTrustModal({
  state,
  onResolved,
}: {
  state: WorkspaceTrustState;
  /** Called with the directory once trusted or continued restricted. */
  onResolved: (directory: string) => void;
}) {
  const [current, setCurrent] = useState(state);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const dialogRef = useFocusTrap<HTMLDivElement>(true);
  const prompt = current.prompt;

  const continueRestricted = useCallback(() => {
    if (prompt) {
      rememberRestrictedContinue(current.directory, prompt.fingerprint);
    }
    onResolved(current.directory);
  }, [current.directory, prompt, onResolved]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        // A grant in flight must not be "declined" by Escape while
        // the POST still lands behind the closed modal.
        if (!busy) continueRestricted();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [continueRestricted, busy]);

  if (!prompt) return null;

  const trust = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const next = await grantWorkspaceTrust(
        current.directory,
        prompt.fingerprint,
      );
      if (next.trusted) {
        showLocalToast({
          title: "Workspace trusted",
          body: "Its project configuration applies to new threads.",
        });
        onResolved(current.directory);
      } else {
        // Granted one fingerprint, another is already waiting (the
        // definitions changed again): show the fresh prompt.
        setCurrent(next);
      }
    } catch (cause) {
      if (cause instanceof ApiError && cause.status === 409) {
        // Definitions changed while the modal was open. Nothing was
        // granted; re-fetch and show exactly what would run now.
        try {
          const fresh = await getWorkspaceTrust(current.directory);
          if (fresh.trusted) {
            onResolved(current.directory);
            return;
          }
          setCurrent(fresh);
          setError(
            "This workspace's configuration changed while you were reviewing it. Nothing was trusted — review the updated list.",
          );
        } catch {
          setError(
            "This workspace's configuration changed, and the updated list could not be loaded. Nothing was trusted.",
          );
        }
      } else {
        setError(
          cause instanceof Error
            ? cause.message
            : "Trust could not be saved. Nothing was trusted.",
        );
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50">
      <div aria-hidden="true" className="absolute inset-0 bg-black/60 backdrop-blur-sm" />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div
          ref={dialogRef}
          role="alertdialog"
          aria-modal="true"
          aria-label="Trust this workspace?"
          aria-describedby="workspace-trust-description"
          tabIndex={-1}
          className="pointer-events-auto flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl outline-none focus-visible:ring-2 focus-visible:ring-transparent"
        >
          <header className="flex shrink-0 items-start gap-3 px-5 pt-5">
            <span className="grid size-10 shrink-0 place-items-center rounded-xl border border-warning/40 bg-warning/10 text-warning">
              <Icon name="shield" className="size-5" />
            </span>
            <div className="min-w-0 flex-1">
              <h2 className="text-base font-semibold text-foreground">
                Trust this workspace?
              </h2>
              <p
                dir="auto"
                className="mt-0.5 break-all text-start text-sm text-muted"
              >
                {prompt.workspace}
              </p>
            </div>
          </header>

          <div className="min-h-0 overflow-y-auto px-5 py-4">
            <p
              id="workspace-trust-description"
              className="text-sm leading-relaxed text-muted"
            >
              This workspace&apos;s own configuration wants to run or loosen
              the items below. They are held back until you trust this exact
              configuration — if it changes later, Rally asks again. Command
              contents and secrets are never shown here.
            </p>
            <ul className="mt-3 flex flex-col divide-y divide-border rounded-xl border border-border">
              {prompt.held.map((held, index) => (
                <li
                  key={`${held.kind}-${index}`}
                  className="flex items-baseline gap-3 px-3 py-2"
                >
                  <span className="w-28 shrink-0 text-xs font-medium uppercase tracking-wide text-muted">
                    {heldKindLabel(held.kind)}
                  </span>
                  <span
                    dir="auto"
                    className="min-w-0 flex-1 break-all text-start text-sm text-foreground"
                  >
                    {held.detail}
                  </span>
                </li>
              ))}
            </ul>
            {prompt.truncated && (
              <p role="alert" className="mt-3 text-sm text-warning">
                This workspace is too large for Rally to fingerprint
                completely, so it cannot be trusted and stays restricted.
              </p>
            )}
            {error && (
              <p role="alert" className="mt-3 text-sm text-danger">
                {error}
              </p>
            )}
          </div>

          <footer className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-4">
            <Button
              variant="secondary"
              data-focus-first
              onClick={continueRestricted}
              disabled={busy}
              title="Keep the items above held back for this session"
              className="ms-auto"
            >
              Continue restricted
            </Button>
            <button
              type="button"
              onClick={() => void trust()}
              disabled={busy || prompt.truncated}
              className="inline-flex h-8 shrink-0 items-center gap-2 rounded-lg bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-wait disabled:opacity-60"
            >
              {busy ? "Trusting…" : "Trust workspace"}
            </button>
          </footer>
        </div>
      </div>
    </div>
  );
}

/**
 * Queue of trust prompts for the opened workspaces: checks each
 * project directory once per fingerprint, shows one modal at a time.
 * A check failure is silent here (the connection banner already
 * covers an unreachable server; definitions stay held either way —
 * fail-closed, never fail-open).
 */
export function WorkspaceTrustGate({
  directories,
}: {
  directories: string[];
}) {
  const [queue, setQueue] = useState<
    { source: string; state: WorkspaceTrustState }[]
  >([]);
  const checkedRef = useRef<Set<string>>(new Set());
  const inFlightRef = useRef<Set<string>>(new Set());
  const suppressedRef = useRef<Set<string>>(new Set());
  const attemptsRef = useRef<Map<string, number>>(new Map());
  const openRef = useRef<Set<string>>(new Set(directories));
  const [tick, setTick] = useState(0);
  // Stable identity: the parent rebuilds the array every render, and
  // an unstable dep would restart checks on any re-render.
  const directoriesKey = directories.join("\n");
  openRef.current = new Set(directoriesKey.split("\n").filter(Boolean));

  // Prune queue/checked/attempts for projects no longer open, so
  // re-adding a project gets a fresh check instead of a stale prompt
  // or an exhausted retry budget.
  const prevDirectoriesRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    const open = openRef.current;
    const removed = [...prevDirectoriesRef.current].filter(
      (directory) => !open.has(directory),
    );
    prevDirectoriesRef.current = new Set(open);
    if (removed.length === 0) return;
    setQueue((prev) => prev.filter((item) => open.has(item.source)));
    for (const directory of removed) {
      checkedRef.current.delete(directory);
      attemptsRef.current.delete(directory);
    }
    // Suppression is keyed by canonical directory, which cannot be
    // mapped back to a removed source reliably; clearing it on any
    // removal errs toward re-prompting, never toward silence.
    suppressedRef.current.clear();
  }, [directoriesKey]);

  useEffect(() => {
    const onChanged = (event: Event) => {
      const detail = (event as CustomEvent<WorkspaceTrustChangedDetail>)
        .detail;
      if (!detail?.state?.directory) return;
      if (detail.action === "revoke") {
        // Owner just revoked in Settings: do not pop a prompt over
        // Settings. Restricted is fail-closed; prompt returns next
        // launch or when definitions change.
        suppressedRef.current.add(detail.state.directory);
        setQueue((prev) =>
          prev.filter((item) => item.state.directory !== detail.state.directory),
        );
      } else if (detail.state.trusted) {
        setQueue((prev) =>
          prev.filter((item) => item.state.directory !== detail.state.directory),
        );
      }
      // Grant that returned a fresh untrusted prompt: the open modal
      // shows it via setCurrent; never drop/suppress it here.
    };
    window.addEventListener(WORKSPACE_TRUST_CHANGED_EVENT, onChanged);
    return () =>
      window.removeEventListener(WORKSPACE_TRUST_CHANGED_EVENT, onChanged);
  }, []);

  useEffect(() => {
    for (const directory of directoriesKey.split("\n").filter(Boolean)) {
      if (
        checkedRef.current.has(directory) ||
        inFlightRef.current.has(directory)
      ) {
        continue;
      }
      inFlightRef.current.add(directory);
      void getWorkspaceTrust(directory)
        .then((state) => {
          if (!openRef.current.has(directory)) return;
          checkedRef.current.add(directory);
          attemptsRef.current.delete(directory);
          if (suppressedRef.current.has(state.directory)) return;
          if (state.trusted || !state.prompt) return;
          if (
            restrictedContinueRemembered(
              state.directory,
              state.prompt.fingerprint,
            )
          ) {
            return;
          }
          setQueue((prev) =>
            prev.some((item) => item.state.directory === state.directory)
              ? prev
              : [...prev, { source: directory, state }],
          );
        })
        .catch(() => {
          // Bounded retry with backoff: a transient failure at
          // startup must not lose the prompt for the session, and a
          // persistent failure must not tight-loop.
          const attempts = (attemptsRef.current.get(directory) ?? 0) + 1;
          attemptsRef.current.set(directory, attempts);
          if (attempts <= 3) {
            const delay = [2000, 5000, 15000][attempts - 1] ?? 15000;
            window.setTimeout(() => setTick((value) => value + 1), delay);
          }
        })
        .finally(() => {
          inFlightRef.current.delete(directory);
        });
    }
    // No cancellation: an effect rerun must not discard an in-flight
    // check whose directory the new run would skip as already seen.
  }, [directoriesKey, tick]);

  const head = queue.find((item) => openRef.current.has(item.source));
  if (!head) return null;
  return (
    <WorkspaceTrustModal
      key={head.state.directory}
      state={head.state}
      onResolved={(directory) =>
        setQueue((prev) =>
          prev.filter((item) => item.state.directory !== directory),
        )
      }
    />
  );
}
