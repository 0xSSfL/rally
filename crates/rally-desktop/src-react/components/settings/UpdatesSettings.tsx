/**
 * Settings → Updates: current vs latest rally desktop version from
 * GitHub releases and "Check now". The update flow itself — confirm,
 * download progress, SHA256SUMS verification, restart prompt, or the
 * copyable verified command for .deb/.rpm — lives in the centered
 * update-flow popup (components/UpdateFlowPopup.tsx); this page only
 * shows status and opens it. Nothing installs without the explicit
 * explicit "Download & install" click in the popup.
 */
import { useEffect, useState } from "react";

import {
  checkForUpdates,
  formatBytes,
  installKindLabel,
  openUpdateFlow,
  restartIntoUpdate,
  updatesNativeAvailable,
  useUpdateFlowInstalling,
  useUpdateCheck,
} from "../../lib/updates";
import { Icon } from "../icons";
import { Badge, Button, Card, Row } from "../ui";

export function UpdatesSettings() {
  // `installed` lives in the shared store: it survives this page
  // remounting, hides the banner, and blocks a second install this
  // session while keeping the restart path here.
  const { status, error, checking, checkedAt, installed: outcome } = useUpdateCheck();
  const [restartLater, setRestartLater] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);
  const native = updatesNativeAvailable();
  const flowInstalling = useUpdateFlowInstalling();

  // Show the shared launch check; only fetch here if nobody has yet.
  useEffect(() => {
    void checkForUpdates();
  }, []);

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Desktop updates"
        description="Checked against rally's GitHub releases. Downloads are verified against the release SHA256SUMS before anything is replaced."
        actions={
          <Button
            variant="outline"
            disabled={checking || flowInstalling}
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
          <div className="flex flex-wrap items-center gap-3">
            <Button variant="primary" onClick={openUpdateFlow}>
              <Icon name="download" className="size-3.5" />
              Update…
            </Button>
            <span className="text-sm text-muted">
              Opens the update popup: release notes, download progress, and checksum
              verification in one place.
            </span>
          </div>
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
