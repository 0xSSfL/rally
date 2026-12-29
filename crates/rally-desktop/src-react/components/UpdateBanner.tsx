/**
 * "A new rally is available" banner. Checks GitHub once per launch
 * (shared with Settings → Updates via lib/updates.ts); a failed check is
 * silent here — Settings shows the error when the user checks manually.
 * The banner never installs anything itself: it routes to Settings →
 * Updates, where the user confirms and the shell verifies the download
 * against the release SHA256SUMS before replacing the AppImage (or shows
 * the verified install command for .deb/.rpm). Dismissing hides this
 * version only; the next release banners again.
 */
import { Link } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import {
  bannerVisible,
  checkForUpdates,
  dismissUpdate,
  useUpdateCheck,
} from "../lib/updates";
import { Icon } from "./icons";

export function UpdateBanner() {
  const { status, installed } = useUpdateCheck();
  const [dismissed, setDismissed] = useState(false);

  useEffect(() => {
    void checkForUpdates();
  }, []);

  if (dismissed || !bannerVisible(status, undefined, installed) || !status?.latestVersion) return null;

  return (
    <div
      role="status"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-accent/40 bg-accent/10 px-4 py-2 text-sm text-foreground"
    >
      <Icon name="download" className="size-4 shrink-0 text-accent" />
      <span className="min-w-0 flex-1">
        <span className="font-medium">Rally {status.latestVersion} is available.</span>{" "}
        <span className="text-muted">
          You&apos;re on {status.currentVersion}
          {status.canInstallInApp
            ? " — the AppImage can update in place, verified against the release checksums, with the current version kept as a rollback copy."
            : " — see Settings → Updates for how this install updates."}
        </span>
      </span>
      {status.releaseUrl && (
        <a
          href={status.releaseUrl}
          target="_blank"
          rel="noreferrer"
          className="shrink-0 rounded-md px-2 py-1 text-sm text-accent outline-none hover:underline focus-visible:ring-2 focus-visible:ring-accent"
        >
          Release notes
        </a>
      )}
      <Link
        to="/settings/$section"
        params={{ section: "updates" }}
        className="shrink-0 rounded-md border border-accent/40 bg-surface px-3 py-1 text-sm font-medium text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent"
      >
        Update…
      </Link>
      <button
        type="button"
        aria-label={`Dismiss update notice for rally ${status.latestVersion}`}
        title="Dismiss until the next release"
        onClick={() => {
          if (status.latestVersion) dismissUpdate(status.latestVersion);
          setDismissed(true);
        }}
        className="shrink-0 rounded-md p-1 text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
      >
        <Icon name="x" className="size-4" />
      </button>
    </div>
  );
}
