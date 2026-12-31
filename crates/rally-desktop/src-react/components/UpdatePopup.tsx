/**
 * "A new rally is available" popup, centered on screen. Checks GitHub
 * once per launch (shared with Settings → Updates via lib/updates.ts);
 * a failed check is silent here — Settings shows the error when the
 * user checks manually. The popup never installs anything itself: it
 * opens the update flow popup, where the user confirms and the shell
 * verifies the download against the release SHA256SUMS before
 * replacing the AppImage (or shows the verified install command for
 * .deb/.rpm). Dismissing (X, Dismiss, backdrop, or Escape) hides this
 * version only; the next release pops up again.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import {
  checkForUpdates,
  dismissUpdate,
  openUpdateFlow,
  updatePopupVisible,
  useUpdateCheck,
  useUpdateFlowOpen,
} from "../lib/updates";
import { Icon } from "./icons";
import { Button } from "./ui";

export function UpdatePopup() {
  const { status, installed } = useUpdateCheck();
  const [dismissed, setDismissed] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void checkForUpdates();
  }, []);

  const flowOpen = useUpdateFlowOpen();
  const visible =
    !dismissed &&
    !flowOpen &&
    updatePopupVisible(status, undefined, installed) &&
    !!status?.latestVersion;

  const dismiss = useCallback(() => {
    if (status?.latestVersion) dismissUpdate(status.latestVersion);
    setDismissed(true);
  }, [status?.latestVersion]);

  useEffect(() => {
    if (!visible) return;
    const previouslyFocused = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // Topmost dialog wins: don't let one Escape also close a dialog
        // underneath.
        event.stopPropagation();
        dismiss();
      } else if (event.key === "Tab") {
        const focusable = dialogRef.current?.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])',
        );
        if (!focusable || focusable.length === 0) return;
        const first = focusable[0]!;
        const last = focusable[focusable.length - 1]!;
        const onCard = document.activeElement === dialogRef.current;
        if (event.shiftKey && (onCard || document.activeElement === first)) {
          event.preventDefault();
          last.focus();
        } else if (!event.shiftKey && (onCard || document.activeElement === last)) {
          event.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      previouslyFocused?.focus?.();
    };
  }, [visible, dismiss]);

  if (!visible || !status?.latestVersion) return null;

  return (
    <div className="fixed inset-0 z-50">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) dismiss();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-label={`Rally ${status.latestVersion} is available`}
          tabIndex={-1}
          // ring-transparent opts out of the global :focus-visible outline
          // (index.css) — the card takes initial focus, but a blue frame
          // around the whole popup is not a focus indicator anyone needs.
          className="pointer-events-auto flex max-h-[85vh] w-full max-w-md flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl outline-none focus-visible:ring-2 focus-visible:ring-transparent"
        >
          <header className="flex shrink-0 items-start gap-3 px-5 pt-5">
            <span className="grid size-10 shrink-0 place-items-center rounded-xl border border-accent/40 bg-accent/10 text-accent">
              <Icon name="download" className="size-5" />
            </span>
            <div className="min-w-0 flex-1">
              <h2 className="text-base font-semibold text-foreground">
                Rally {status.latestVersion} is available
              </h2>
              <p className="mt-0.5 text-sm text-muted">You&apos;re on {status.currentVersion}.</p>
            </div>
            <button
              type="button"
              onClick={dismiss}
              aria-label={`Dismiss update notice for rally ${status.latestVersion}`}
              title="Dismiss until the next release"
              className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="x" className="size-4" />
            </button>
          </header>

          <div className="min-h-0 overflow-y-auto px-5 py-4">
            <p className="text-sm leading-relaxed text-muted">
              {status.canInstallInApp
                ? "The AppImage can update in place, verified against the release checksums, with the current version kept as a rollback copy."
                : "See Settings → Updates for how this install updates."}
            </p>
          </div>

          <footer className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-4">
            {status.releaseUrl && (
              <a
                href={status.releaseUrl}
                target="_blank"
                rel="noreferrer"
                className="mr-auto shrink-0 rounded-md px-2 py-1 text-sm text-accent outline-none hover:underline focus-visible:ring-2 focus-visible:ring-accent"
              >
                Release notes
              </a>
            )}
            <Button
              variant="secondary"
              onClick={dismiss}
              title="Dismiss until the next release"
              className={status.releaseUrl ? "" : "ml-auto"}
            >
              Dismiss
            </Button>
            <button
              type="button"
              onClick={() => {
                setDismissed(true);
                openUpdateFlow();
              }}
              className="inline-flex h-8 shrink-0 items-center gap-2 rounded-lg bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent"
            >
              Update…
            </button>
          </footer>
        </div>
      </div>
    </div>
  );
}
