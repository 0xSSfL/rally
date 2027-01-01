/**
 * The update flow as one centered floating popup: available →
 * downloading → verifying checksum → ready to restart (or error with
 * retry). Settings → Updates keeps status + "Check now" and opens
 * this; the banner / notice popup's "Update…" opens it directly.
 *
 * Presentation only: the download, SHA256SUMS verification, rollback
 * copy, and restart all stay in the shell via lib/updates.ts. There
 * is no cancel command in the shell, so the popup never pretends to
 * cancel: Escape / backdrop / minimize during a download shrinks it
 * to a progress pill and the download keeps running; clicking the
 * pill reopens the popup on the live state. Mounted once at the
 * root, so navigating (Settings included) never unmounts a download.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import { copyText } from "../lib/clipboard";
import {
  checkForUpdates,
  closeUpdateFlow,
  dismissUpdate,
  formatBytes,
  installUpdate,
  minimizeUpdateFlow,
  openUpdateFlow,
  progressPercent,
  restartIntoUpdate,
  setUpdateFlowInstalling,
  updateFlowPhase,
  useUpdateCheck,
  useUpdateFlowMinimized,
  useUpdateFlowOpen,
  type InstallOutcome,
  type UpdateFlowPhase,
  type UpdateProgress,
  type UpdateStatus,
} from "../lib/updates";
import { Icon } from "./icons";
import { Markdown } from "./Markdown";
import { Button } from "./ui";

function phaseLabel(progress: UpdateProgress | null): string {
  switch (progress?.phase) {
    case "verifying":
      return "Verifying checksum…";
    case "installing":
      return "Installing (keeping a rollback copy)…";
    case "done":
      return "Installed.";
    default: {
      const done = formatBytes(progress?.downloaded);
      const total = formatBytes(progress?.total);
      return done && total ? `Downloading… ${done} of ${total}` : "Downloading…";
    }
  }
}

export interface UpdateFlowCardProps {
  phase: UpdateFlowPhase;
  status: UpdateStatus | null;
  checking: boolean;
  checkError: string | null;
  progress: UpdateProgress | null;
  outcome: InstallOutcome | null;
  installError: string | null;
  copied: boolean;
  onInstall: () => void;
  onDismissLater: () => void;
  onClose: () => void;
  onMinimize: () => void;
  onRestart: () => void;
  onCopyCommand: () => void;
}

const TITLES: Record<UpdateFlowPhase, (status: UpdateStatus | null, outcome: InstallOutcome | null) => string> = {
  available: (status) => `Update to rally ${status?.latestVersion ?? ""}`.trim(),
  manual: (status) => `Update to rally ${status?.latestVersion ?? ""}`.trim(),
  installing: (status) => `Updating to rally ${status?.latestVersion ?? ""}`.trim(),
  ready: (_status, outcome) => `Rally ${outcome?.version ?? ""} is installed`.trim(),
  error: () => "Update failed",
  uptodate: (status) => (status ? "You're up to date" : "Desktop updates"),
};

const ICONS: Record<UpdateFlowPhase, "download" | "check" | "shield" | "info"> = {
  available: "download",
  manual: "download",
  installing: "download",
  ready: "check",
  error: "info",
  uptodate: "check",
};

/** Presentational card; the container below wires the shared store. */
export function UpdateFlowCard(props: UpdateFlowCardProps) {
  const { phase, status, progress, outcome } = props;
  const percent = progressPercent(progress);
  const size = formatBytes(status?.assetSize);

  return (
    <div className="flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl">
      <header className="flex shrink-0 items-start gap-3 px-5 pt-5">
        <span className="grid size-10 shrink-0 place-items-center rounded-xl border border-accent/40 bg-accent/10 text-accent">
          <Icon name={ICONS[phase]} className="size-5" />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-base font-semibold text-foreground">
            {TITLES[phase](status, outcome)}
          </h2>
          <p className="mt-0.5 text-sm text-muted">
            {phase === "ready"
              ? "Restart to run the new version."
              : status
                ? `You're on ${status.currentVersion}${status.latestVersion && status.updateAvailable ? ` → ${status.latestVersion}` : ""}${size && phase !== "uptodate" ? ` · ${size}` : ""}`
                : props.checking
                  ? "Checking GitHub…"
                  : "Desktop updates, verified against SHA256SUMS."}
          </p>
        </div>
        {phase === "installing" ? (
          <button
            type="button"
            onClick={props.onMinimize}
            aria-label="Minimize update progress (download keeps running)"
            title="Minimize — download keeps running"
            className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="expand" className="size-4 rotate-45" />
          </button>
        ) : (
          <button
            type="button"
            onClick={props.onClose}
            aria-label="Close update popup"
            className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="x" className="size-4" />
          </button>
        )}
      </header>

      <div className="min-h-0 overflow-y-auto px-5 py-4">
        {(phase === "available" || phase === "manual") && status && (
          <>
            <p className="text-sm leading-relaxed text-muted">
              {phase === "available"
                ? `The AppImage updates in place${status.installPath ? `, replacing ${status.installPath}` : ""}, verified against the release SHA256SUMS before anything is replaced, with ${status.currentVersion} kept next to it as a rollback copy. You'll be asked before restarting.`
                : (status.message ?? "This install updates outside the app.")}
            </p>
            {phase === "manual" && status.assetUrl && (
              <p className="pt-3 text-sm text-muted">
                Or download{" "}
                <a
                  href={status.assetUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="text-accent hover:underline"
                >
                  {status.assetName}
                </a>{" "}
                yourself and check it against the release SHA256SUMS.
              </p>
            )}
            {phase === "manual" && status.installCommand && (
              <div className="pt-3">
                <div className="flex items-start gap-2">
                  <code className="min-w-0 flex-1 whitespace-pre-wrap break-all rounded-lg bg-surface px-3 py-2 font-mono text-xs leading-relaxed text-foreground">
                    {status.installCommand}
                  </code>
                  <Button variant="outline" onClick={props.onCopyCommand}>
                    {props.copied ? "Copied" : "Copy"}
                  </Button>
                </div>
              </div>
            )}
            {status.releaseNotes && (
              <div className="mt-4 border-t border-border pt-4">
                <h3 className="pb-2 text-sm font-medium text-foreground">Release notes</h3>
                <div tabIndex={0} className="max-h-56 overflow-y-auto pr-1 text-sm outline-none focus-visible:ring-2 focus-visible:ring-accent">
                  <Markdown text={status.releaseNotes} />
                </div>
              </div>
            )}
          </>
        )}

        {phase === "installing" && (
          <div aria-live="polite">
            <p className="text-sm text-foreground">{phaseLabel(progress)}</p>
            <div
              role="progressbar"
              aria-label="Update download progress"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={percent ?? undefined}
              className="mt-3 h-1.5 overflow-hidden rounded-full bg-surface"
            >
              <div
                className="h-full rounded-full bg-accent transition-[width] duration-200"
                style={{ width: `${percent ?? 4}%` }}
              />
            </div>
            <p className="mt-3 flex items-center gap-1.5 text-sm text-muted">
              <Icon name="shield" className="size-4 shrink-0 text-accent" />
              Nothing is replaced until the checksum matches. Minimizing keeps the
              download running.
            </p>
          </div>
        )}

        {phase === "ready" && outcome && (
          <>
            <p className="text-sm leading-relaxed text-muted">
              This window still runs the old version until you restart. Your previous
              version is kept as a rollback copy — delete it yourself once the new
              version has run well.
            </p>
            <p className="mt-3 break-all rounded-lg bg-surface px-3 py-2 font-mono text-xs leading-relaxed text-muted">
              {outcome.path}
              <br />
              rollback: {outcome.rollbackPath}
            </p>
            {props.installError && (
              <p role="alert" className="pt-3 text-sm text-danger">
                {props.installError}
              </p>
            )}
          </>
        )}

        {phase === "error" && (
          <p role="alert" className="text-sm leading-relaxed text-danger">
            {props.installError ?? "The update did not finish. Nothing was replaced."}
          </p>
        )}

        {phase === "uptodate" && (
          <p className="text-sm leading-relaxed text-muted">
            {props.checkError ??
              (props.checking
                ? "Checking GitHub for the latest release…"
                : `Rally ${status?.currentVersion ?? ""} is the latest release.`.trim())}
          </p>
        )}
      </div>

      <footer className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-4">
        {status?.releaseUrl && (phase === "available" || phase === "manual" || phase === "uptodate") && (
          <a
            href={status.releaseUrl}
            target="_blank"
            rel="noreferrer"
            className="mr-auto shrink-0 rounded-md px-2 py-1 text-sm text-accent outline-none hover:underline focus-visible:ring-2 focus-visible:ring-accent"
          >
            Release notes
          </a>
        )}
        {phase === "available" && (
          <>
            <Button variant="secondary" onClick={props.onDismissLater} title="Dismiss until the next release" className="ml-auto">
              Later
            </Button>
            <Button variant="primary" onClick={props.onInstall}>
              <Icon name="download" className="size-3.5" />
              Download &amp; install
            </Button>
          </>
        )}
        {phase === "manual" && (
          <Button variant="primary" onClick={props.onClose} className="ml-auto">
            Done
          </Button>
        )}
        {phase === "installing" && (
          <Button variant="secondary" onClick={props.onMinimize} className="ml-auto">
            Minimize
          </Button>
        )}
        {phase === "ready" && (
          <>
            <Button variant="ghost" onClick={props.onClose} className="ml-auto">
              Later — I&apos;ll restart myself
            </Button>
            <Button variant="primary" onClick={props.onRestart}>
              Restart rally now
            </Button>
          </>
        )}
        {phase === "error" && (
          <>
            <Button variant="secondary" onClick={props.onClose} className="ml-auto">
              Close
            </Button>
            <Button variant="primary" onClick={props.onInstall}>
              <Icon name="refresh" className="size-3.5" />
              Retry
            </Button>
          </>
        )}
        {phase === "uptodate" && (
          <Button variant="primary" onClick={props.onClose} className="ml-auto">
            Done
          </Button>
        )}
      </footer>
    </div>
  );
}

export function UpdateFlowPopup() {
  const open = useUpdateFlowOpen();
  const { status, error: checkError, checking, installed: outcome } = useUpdateCheck();
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const minimized = useUpdateFlowMinimized();
  const [copied, setCopied] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);

  const phase = updateFlowPhase({ status, installed: outcome, installing, installError });
  const visible = open && !minimized;
  const pill = minimized && (phase === "installing" || phase === "ready" || phase === "error");

  const install = useCallback(async () => {
    setInstalling(true);
    setUpdateFlowInstalling(true);
    setInstallError(null);
    setProgress(null);
    try {
      await installUpdate(setProgress);
    } catch (caught) {
      setInstallError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setInstalling(false);
      setUpdateFlowInstalling(false);
    }
  }, []);

  const installingRef = useRef(installing);
  installingRef.current = installing;
  const close = useCallback(() => {
    // Never kill a download by closing: shrink to the pill instead.
    if (installingRef.current) {
      minimizeUpdateFlow();
      return;
    }
    setInstallError(null);
    closeUpdateFlow();
  }, []);

  const dismissLater = useCallback(() => {
    if (status?.latestVersion) dismissUpdate(status.latestVersion);
    close();
  }, [status?.latestVersion, close]);

  const restart = useCallback(() => {
    setInstallError(null);
    void restartIntoUpdate().catch((caught: unknown) =>
      setInstallError(caught instanceof Error ? caught.message : String(caught)),
    );
  }, []);

  const copyCommand = useCallback(async () => {
    if (!status?.installCommand) return;
    if (await copyText(status.installCommand)) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  }, [status?.installCommand]);

  // Opening the popup with no check yet (e.g. from Settings before the
  // launch check lands) runs the shared check, same as Settings did.
  useEffect(() => {
    if (open) void checkForUpdates();
  }, [open]);

  useEffect(() => {
    if (!visible) return;
    const previouslyFocused = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        close();
      } else if (event.key === "Tab") {
        const focusable = dialogRef.current?.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])',
        );
        if (!focusable || focusable.length === 0) return;
        const first = focusable[0]!;
        const last = focusable[focusable.length - 1]!;
        const onCard = document.activeElement === dialogRef.current;
        const outside = !dialogRef.current?.contains(document.activeElement);
        if (outside) {
          event.preventDefault();
          (event.shiftKey ? last : first).focus();
        } else if (event.shiftKey && (onCard || document.activeElement === first)) {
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
  }, [visible, close]);

  return (
    <>
      {pill && (
        <button
          type="button"
          onClick={openUpdateFlow}
          aria-label="Reopen update popup"
          aria-live="polite"
          className="fixed bottom-4 right-4 z-40 flex items-center gap-2 rounded-full border border-border bg-canvas py-2 pl-3 pr-4 text-sm text-foreground shadow-2xl outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent"
        >
          <Icon
            name={phase === "ready" ? "check" : phase === "error" ? "info" : "download"}
            className="size-4 text-accent"
          />
          {phase === "installing"
            ? phaseLabel(progress)
            : phase === "ready"
              ? `Rally ${outcome?.version ?? ""} ready — restart`.trim()
              : "Update failed — retry"}
        </button>
      )}
      {visible && (
        <div className="fixed inset-0 z-50">
          <div
            aria-hidden="true"
            className="absolute inset-0 bg-black/60 backdrop-blur-sm"
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) close();
            }}
          />
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
            <div
              ref={dialogRef}
              role="dialog"
              aria-modal="true"
              aria-label={TITLES[phase](status, outcome)}
              tabIndex={-1}
              className="pointer-events-auto w-full max-w-lg outline-none focus-visible:ring-2 focus-visible:ring-transparent"
            >
              <UpdateFlowCard
                phase={phase}
                status={status}
                checking={checking}
                checkError={checkError}
                progress={progress}
                outcome={outcome}
                installError={installError}
                copied={copied}
                onInstall={() => void install()}
                onDismissLater={dismissLater}
                onClose={close}
                onMinimize={minimizeUpdateFlow}
                onRestart={restart}
                onCopyCommand={() => void copyCommand()}
              />
            </div>
          </div>
        </div>
      )}
    </>
  );
}
