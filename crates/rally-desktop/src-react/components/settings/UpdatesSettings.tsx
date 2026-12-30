/**
 * Settings → Updates: current vs latest rally desktop version from
 * GitHub releases, "Check now", release notes, and the install path for
 * this copy — in-app for AppImage (download, SHA256SUMS verification,
 * rollback copy kept, restart prompt), a copyable verified command for
 * .deb/.rpm (rally never runs sudo itself), manual guidance otherwise.
 * Nothing installs without the explicit confirm step here.
 */
import { useEffect, useState } from "react";

import { copyText } from "../../lib/clipboard";
import {
  checkForUpdates,
  formatBytes,
  installKindLabel,
  installUpdate,
  restartIntoUpdate,
  updatesNativeAvailable,
  useUpdateCheck,
  type UpdateProgress,
} from "../../lib/updates";
import { Icon } from "../icons";
import { Badge, Button, Card, Row } from "../ui";

type Phase = "idle" | "confirm" | "installing";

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

export function UpdatesSettings() {
  // `installed` lives in the shared store: it survives this page
  // remounting, hides the banner, and blocks a second install this
  // session while keeping the restart path here.
  const { status, error, checking, checkedAt, installed: outcome } = useUpdateCheck();
  const [phase, setPhase] = useState<Phase>("idle");
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [restartLater, setRestartLater] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const native = updatesNativeAvailable();

  // Show the shared launch check; only fetch here if nobody has yet.
  useEffect(() => {
    void checkForUpdates();
  }, []);

  const install = async () => {
    setPhase("installing");
    setInstallError(null);
    setProgress(null);
    try {
      await installUpdate(setProgress);
      setPhase("idle");
    } catch (caught) {
      setInstallError(caught instanceof Error ? caught.message : String(caught));
      setPhase("idle");
    }
  };

  const copyCommand = async () => {
    if (!status?.installCommand) return;
    if (await copyText(status.installCommand)) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  const percent =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : null;

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Desktop updates"
        description="Checked against rally's GitHub releases. Downloads are verified against the release SHA256SUMS before anything is replaced."
        actions={
          <Button
            variant="outline"
            disabled={checking || phase === "installing"}
            onClick={() => void checkForUpdates(true)}
          >
            <Icon name="refresh" className={`size-3.5 ${checking ? "animate-spin" : ""}`} />
            {checking ? "Checking…" : "Check now"}
          </Button>
        }
      >
        <Row label="Current version" hint={native ? undefined : "Browser preview build."}>
          <Badge tone="muted">{status?.currentVersion ?? "…"}</Badge>
        </Row>
        <Row
          label="Latest release"
          hint={
            checkedAt
              ? `Last checked ${new Date(checkedAt).toLocaleString()}.`
              : "Not checked yet."
          }
        >
          {status?.latestVersion ? (
            <span className="flex items-center gap-2">
              <Badge tone={status.updateAvailable ? "accent" : "muted"}>
                {status.latestVersion}
              </Badge>
              {status.releaseUrl && (
                <a
                  href={status.releaseUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="text-sm text-accent hover:underline"
                >
                  Release notes
                </a>
              )}
            </span>
          ) : (
            <Badge tone="muted">{checking ? "checking…" : "unknown"}</Badge>
          )}
        </Row>
        <Row label="Status">
          {outcome ? (
            <span className="text-sm font-medium text-foreground">
              Rally {outcome.version} installed — restart to run it.
            </span>
          ) : status ? (
            status.updateAvailable ? (
              <span className="text-sm font-medium text-foreground">
                Update available: {status.currentVersion} → {status.latestVersion}
              </span>
            ) : (
              <span className="flex items-center gap-1.5 text-sm text-foreground">
                <Icon name="check" className="size-4 text-accent" />
                You&apos;re up to date.
              </span>
            )
          ) : (
            <span className="text-sm text-muted">
              {checking ? "Checking GitHub…" : "No check yet."}
            </span>
          )}
        </Row>
        <Row
          label="This install"
          hint={status?.installPath ?? undefined}
        >
          <Badge tone="muted">
            {status ? installKindLabel(status.installKind) : native ? "…" : "Browser preview"}
          </Badge>
        </Row>
        {error && (
          <p role="alert" className="pt-3 text-sm text-danger">
            {error}
          </p>
        )}
      </Card>

      {status?.updateAvailable && !outcome && (
        <Card
          title={`Update to rally ${status.latestVersion}`}
          description={
            status.assetName
              ? `${status.assetName}${formatBytes(status.assetSize) ? ` · ${formatBytes(status.assetSize)}` : ""}`
              : undefined
          }
        >
          {status.message && <p className="pb-3 text-sm text-muted">{status.message}</p>}

          {status.canInstallInApp && phase === "idle" && (
            <div className="flex flex-wrap items-center gap-3">
              <Button variant="primary" onClick={() => setPhase("confirm")}>
                <Icon name="download" className="size-3.5" />
                Download &amp; install {status.latestVersion}
              </Button>
              <span className="text-sm text-muted">
                Verified against SHA256SUMS; your current version is kept next to it as a
                rollback copy.
              </span>
            </div>
          )}

          {status.canInstallInApp && phase === "confirm" && (
            <div className="flex flex-wrap items-center gap-3">
              <span className="text-sm text-foreground">
                Replace {status.installPath ?? "the running AppImage"} with rally{" "}
                {status.latestVersion}? The current file stays as a rollback copy, and
                you&apos;ll be asked before restarting.
              </span>
              <Button variant="primary" onClick={() => void install()}>
                Yes, install it
              </Button>
              <Button variant="ghost" onClick={() => setPhase("idle")}>
                Cancel
              </Button>
            </div>
          )}

          {phase === "installing" && (
            <div aria-live="polite">
              <p className="text-sm text-foreground">{phaseLabel(progress)}</p>
              <div
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={percent ?? undefined}
                className="mt-2 h-1.5 overflow-hidden rounded-full bg-canvas"
              >
                <div
                  className="h-full rounded-full bg-accent transition-[width] duration-200"
                  style={{ width: `${percent ?? 4}%` }}
                />
              </div>
              <p className="mt-2 text-sm text-muted">
                Nothing is replaced until the checksum matches.
              </p>
            </div>
          )}

          {!status.canInstallInApp && status.installCommand && (
            <div>
              <p className="pb-2 text-sm text-foreground">
                Run this in your terminal — it downloads the package, verifies it
                against SHA256SUMS, then installs it:
              </p>
              <div className="flex items-start gap-2">
                <code className="min-w-0 flex-1 whitespace-pre-wrap break-all rounded-lg bg-canvas px-3 py-2 font-mono text-xs leading-relaxed text-foreground">
                  {status.installCommand}
                </code>
                <Button variant="outline" onClick={() => void copyCommand()}>
                  {copied ? "Copied" : "Copy"}
                </Button>
              </div>
              {status.assetUrl && (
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
            </div>
          )}

          {!status.canInstallInApp && !status.installCommand && status.releaseUrl && (
            <p className="text-sm text-muted">
              Get it from the{" "}
              <a
                href={status.releaseUrl}
                target="_blank"
                rel="noreferrer"
                className="text-accent hover:underline"
              >
                release page
              </a>{" "}
              and check the download against SHA256SUMS.
            </p>
          )}

          {installError && (
            <p role="alert" className="pt-3 text-sm text-danger">
              {installError}
            </p>
          )}

          {status.releaseNotes && (
            <div className="mt-4 border-t border-border pt-4">
              <h3 className="pb-2 text-sm font-medium text-foreground">Release notes</h3>
              <pre className="max-h-64 overflow-y-auto whitespace-pre-wrap font-sans text-sm leading-relaxed text-muted">
                {status.releaseNotes}
              </pre>
            </div>
          )}
        </Card>
      )}

      {outcome && restartLater && (
        <Card title={`Rally ${outcome.version} is installed`}>
          <div className="flex flex-wrap items-center gap-3">
            <span className="text-sm text-muted">
              This window still runs the old version until you restart.
            </span>
            <Button
              variant="primary"
              onClick={() => {
                setInstallError(null);
                void restartIntoUpdate().catch((caught: unknown) =>
                  setInstallError(caught instanceof Error ? caught.message : String(caught)),
                );
              }}
            >
              Restart rally now
            </Button>
          </div>
          {installError && (
            <p role="alert" className="pt-3 text-sm text-danger">
              {installError}
            </p>
          )}
        </Card>
      )}

      {outcome && !restartLater && (
        <Card title={`Rally ${outcome.version} is installed`}>
          <p className="text-sm text-muted">
            The new version is at{" "}
            <code className="rounded bg-canvas px-1.5 py-0.5 font-mono text-xs text-foreground">
              {outcome.path}
            </code>
            . Your previous version is kept as a rollback copy at{" "}
            <code className="rounded bg-canvas px-1.5 py-0.5 font-mono text-xs text-foreground">
              {outcome.rollbackPath}
            </code>{" "}
            — delete it yourself once the new version has run well. This window still
            runs the old version until you restart.
          </p>
          {installError && (
            <p role="alert" className="pt-3 text-sm text-danger">
              {installError}
            </p>
          )}
          <div className="flex flex-wrap items-center gap-3 pt-4">
            <Button
              variant="primary"
              onClick={() => {
                setInstallError(null);
                void restartIntoUpdate().catch((caught: unknown) =>
                  setInstallError(caught instanceof Error ? caught.message : String(caught)),
                );
              }}
            >
              Restart rally now
            </Button>
            <Button variant="ghost" onClick={() => setRestartLater(true)}>
              Later — I&apos;ll restart myself
            </Button>
          </div>
        </Card>
      )}

      <Card title="Command line" description="The rally CLI and background service update separately from the desktop app.">
        <Row label="Update the CLI" hint="Same GitHub release, same SHA256SUMS verification; restarts the background service if it is running.">
          <code className="rounded bg-canvas px-2 py-1 font-mono text-xs text-foreground">
            rally upgrade
          </code>
        </Row>
        <Row label="Alias">
          <code className="rounded bg-canvas px-2 py-1 font-mono text-xs text-foreground">
            rally update
          </code>
        </Row>
      </Card>
    </div>
  );
}
