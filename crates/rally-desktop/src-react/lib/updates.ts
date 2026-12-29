/**
 * Desktop updates: check rally's GitHub releases and, for AppImage
 * installs, download + verify (against the release `SHA256SUMS`) +
 * replace with a rollback copy kept — all in the Tauri shell
 * (`src-tauri/src/updates.rs`, no signing key, no updater plugin).
 *
 * deb/rpm installs are never sudo'd from the app: the status carries a
 * copyable command the user runs in their own terminal. In the browser
 * preview there is no shell, so the check runs against the GitHub API
 * directly (read-only, real data) and installing honestly reports that
 * it needs the desktop app.
 *
 * One shared check feeds both the update banner and Settings → Updates,
 * so opening Settings does not re-hit GitHub; "Check now" forces a fresh
 * lookup. A failed background check is silent (no banner); the error is
 * kept for Settings to show.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";

import { GUI_VERSION } from "./serviceVersion";

export const RELEASES_PAGE = "https://github.com/0xSSfL/rally/releases";
const API_LATEST = "https://api.github.com/repos/0xSSfL/rally/releases/latest";
const DOWNLOAD_PREFIX = "https://github.com/0xSSfL/rally/releases/download";
const DISMISSED_KEY = "rally.update.dismissedVersion";
const LAST_CHECK_KEY = "rally.update.lastCheck";
/** Reuse a launch check for this long (GitHub allows 60 unauthenticated
 * API calls an hour per address); "Check now" always forces a fresh one. */
export const CHECK_CACHE_MS = 6 * 60 * 60 * 1000;

export type InstallKind = "appimage" | "deb" | "rpm" | "manual";

/** Mirrors `UpdateStatus` in src-tauri/src/updates.rs. */
export interface UpdateStatus {
  currentVersion: string;
  latestVersion: string | null;
  tag: string | null;
  releaseUrl: string | null;
  releaseNotes: string | null;
  publishedAt: string | null;
  updateAvailable: boolean;
  installKind: InstallKind;
  installPath: string | null;
  assetName: string | null;
  assetSize: number | null;
  assetUrl: string | null;
  installCommand: string | null;
  canInstallInApp: boolean;
  message: string | null;
}

export interface InstallOutcome {
  version: string;
  path: string;
  rollbackPath: string;
}

export interface UpdateProgress {
  phase: "downloading" | "verifying" | "installing" | "done";
  downloaded: number;
  total: number;
}

/** True inside the Tauri desktop shell; false in the browser preview. */
export function updatesNativeAvailable(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

// ---------------------------------------------------------------------------
// versions (semver precedence, mirroring the Rust side)

function parseVersion(value: string): { core: [number, number, number]; pre: string[] } | null {
  const trimmed = value.trim().replace(/^v/, "");
  const withoutBuild = trimmed.split("+")[0] ?? "";
  const [corePart, ...preParts] = withoutBuild.split("-");
  const core = (corePart ?? "").split(".");
  if (core.length !== 3 || core.some((part) => !/^\d+$/.test(part))) return null;
  const pre = preParts.length > 0 ? preParts.join("-").split(".") : [];
  if (pre.some((id) => !/^[0-9A-Za-z-]+$/.test(id))) return null;
  return { core: [Number(core[0]), Number(core[1]), Number(core[2])], pre };
}

/** -1 / 0 / 1, or null when either side is not a version. */
export function compareVersions(a: string, b: string): number | null {
  const left = parseVersion(a);
  const right = parseVersion(b);
  if (!left || !right) return null;
  for (let i = 0; i < 3; i += 1) {
    if (left.core[i] !== right.core[i]) return left.core[i]! < right.core[i]! ? -1 : 1;
  }
  if (left.pre.length === 0 && right.pre.length === 0) return 0;
  if (left.pre.length === 0) return 1;
  if (right.pre.length === 0) return -1;
  for (let i = 0; i < Math.min(left.pre.length, right.pre.length); i += 1) {
    const x = left.pre[i]!;
    const y = right.pre[i]!;
    const xNum = /^\d+$/.test(x);
    const yNum = /^\d+$/.test(y);
    const ord =
      xNum && yNum
        ? Math.sign(Number(x) - Number(y))
        : xNum
          ? -1
          : yNum
            ? 1
            : x < y
              ? -1
              : x > y
                ? 1
                : 0;
    if (ord !== 0) return ord;
  }
  return Math.sign(left.pre.length - right.pre.length);
}

export function formatBytes(bytes: number | null | undefined): string | null {
  if (!bytes || bytes <= 0) return null;
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = units[0]!;
  for (let i = 1; i < units.length && value >= 1024; i += 1) {
    value /= 1024;
    unit = units[i]!;
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${unit}`;
}

export function installKindLabel(kind: InstallKind): string {
  switch (kind) {
    case "appimage":
      return "AppImage";
    case "deb":
      return "Debian package (.deb)";
    case "rpm":
      return "RPM package (.rpm)";
    case "manual":
      return "Manual / development build";
  }
}

// ---------------------------------------------------------------------------
// browser-preview check (real GitHub data, no shell to install with)

interface GitHubAsset {
  name?: unknown;
  browser_download_url?: unknown;
  size?: unknown;
}

/**
 * Build an {@link UpdateStatus} from a GitHub "latest release" payload.
 * Pure and exported for tests; the browser-preview path uses it with
 * install kind `manual`, the shell computes its own status in Rust.
 * Download URLs are only trusted when they are the exact expected
 * release URL — anything else is dropped, never linked as a download.
 */
export function statusFromGitHubRelease(
  body: unknown,
  currentVersion: string = GUI_VERSION,
): UpdateStatus {
  const record = (body ?? {}) as Record<string, unknown>;
  const tag = typeof record.tag_name === "string" ? record.tag_name : null;
  if (!tag || parseVersion(tag) === null) {
    throw new Error("The latest rally release has no usable version tag.");
  }
  const latestVersion = tag.replace(/^v/, "");
  const updateAvailable = compareVersions(latestVersion, currentVersion) === 1;
  const releaseUrl =
    typeof record.html_url === "string" && record.html_url.startsWith(`${RELEASES_PAGE}/`)
      ? record.html_url
      : `${RELEASES_PAGE}/tag/${tag}`;
  const notes =
    typeof record.body === "string" && record.body.trim().length > 0
      ? record.body.trim().slice(0, 4000)
      : null;
  const assetName = `rally-desktop-${tag}-linux-x64.AppImage`;
  const assets = Array.isArray(record.assets) ? (record.assets as GitHubAsset[]) : [];
  const asset = assets.find((item) => item.name === assetName);
  const sums = assets.find((item) => item.name === "SHA256SUMS");
  const expectedAssetUrl = `${DOWNLOAD_PREFIX}/${tag}/${assetName}`;
  const expectedSumsUrl = `${DOWNLOAD_PREFIX}/${tag}/SHA256SUMS`;
  const assetOk = asset?.browser_download_url === expectedAssetUrl;
  const sumsOk = sums?.browser_download_url === expectedSumsUrl;
  return {
    currentVersion,
    latestVersion,
    tag,
    releaseUrl,
    releaseNotes: notes,
    publishedAt: typeof record.published_at === "string" ? record.published_at : null,
    updateAvailable,
    installKind: "manual",
    installPath: null,
    assetName,
    assetSize: typeof asset?.size === "number" && asset.size > 0 ? asset.size : null,
    assetUrl: assetOk ? expectedAssetUrl : null,
    installCommand:
      updateAvailable && assetOk && sumsOk
        ? `curl -LO '${expectedAssetUrl}' && curl -LO '${expectedSumsUrl}' && ` +
          `sha256sum -c SHA256SUMS --ignore-missing && chmod +x '${assetName}'`
        : null,
    canInstallInApp: false,
    message: updateAvailable
      ? "Browser preview: this check is real, but installing needs the rally desktop " +
        "app (AppImage installs update in place; .deb/.rpm get a verified install " +
        "command). Download the AppImage below, or open rally desktop and use " +
        "Settings → Updates."
      : null,
  };
}

async function checkInBrowser(): Promise<UpdateStatus> {
  let response: Response;
  try {
    response = await fetch(API_LATEST, {
      headers: { accept: "application/vnd.github+json" },
    });
  } catch {
    throw new Error("Could not check for updates. Check your network and try again.");
  }
  if (response.status === 404) {
    throw new Error(`No rally release is published yet. See ${RELEASES_PAGE}.`);
  }
  if (response.status === 403 || response.status === 429) {
    throw new Error(
      "GitHub's API rate limit is reached for this address. Wait a few minutes, then check again.",
    );
  }
  if (!response.ok) {
    throw new Error(
      `Could not check for updates: GitHub returned HTTP ${response.status}. Try again in a few minutes.`,
    );
  }
  return statusFromGitHubRelease(await response.json());
}

function errorText(error: unknown): string {
  if (typeof error === "string" && error.length > 0) return error;
  if (error instanceof Error && error.message) return error.message;
  return "Could not check for updates. Try again in a few minutes.";
}

// ---------------------------------------------------------------------------
// shared check state (banner + Settings)

export interface UpdateCheckState {
  status: UpdateStatus | null;
  error: string | null;
  checking: boolean;
  /** Epoch ms of the last completed check (success or failure). */
  checkedAt: number | null;
}

let state: UpdateCheckState = { status: null, error: null, checking: false, checkedAt: null };
let inflight: Promise<UpdateCheckState> | null = null;
const listeners = new Set<() => void>();

function publish(next: UpdateCheckState): void {
  state = next;
  for (const listener of listeners) listener();
}

export function subscribeUpdateCheck(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function updateCheckState(): UpdateCheckState {
  return state;
}

/** React view of the shared check state (banner + Settings). */
export function useUpdateCheck(): UpdateCheckState {
  return useSyncExternalStore(subscribeUpdateCheck, updateCheckState, updateCheckState);
}

interface CachedCheck {
  checkedAt: number;
  status: UpdateStatus;
}

/** A cached check is reusable only while fresh and for this exact build. */
export function freshCachedCheck(
  cached: CachedCheck | null,
  now: number,
  currentVersion: string = GUI_VERSION,
): CachedCheck | null {
  if (!cached || typeof cached.checkedAt !== "number" || !cached.status) return null;
  if (now - cached.checkedAt > CHECK_CACHE_MS || cached.checkedAt > now) return null;
  if (cached.status.currentVersion !== currentVersion) return null;
  return cached;
}

function readCachedCheck(): CachedCheck | null {
  try {
    const raw = safeStorage()?.getItem(LAST_CHECK_KEY);
    return raw ? freshCachedCheck(JSON.parse(raw) as CachedCheck, Date.now()) : null;
  } catch {
    return null;
  }
}

function writeCachedCheck(status: UpdateStatus, checkedAt: number): void {
  try {
    safeStorage()?.setItem(LAST_CHECK_KEY, JSON.stringify({ checkedAt, status }));
  } catch {
    // Cache is an optimisation only.
  }
}

/**
 * Check for updates. Concurrent callers share one request; without
 * `force`, a completed check is reused (the banner checks once per
 * launch, Settings shows that result until "Check now"), and a fresh
 * cached check from a previous launch is reused instead of hitting
 * GitHub on every start.
 */
export function checkForUpdates(force = false): Promise<UpdateCheckState> {
  if (inflight) return inflight;
  if (!force && state.checkedAt !== null) return Promise.resolve(state);
  if (!force) {
    const cached = readCachedCheck();
    if (cached) {
      publish({
        status: cached.status,
        error: null,
        checking: false,
        checkedAt: cached.checkedAt,
      });
      return Promise.resolve(state);
    }
  }
  publish({ ...state, checking: true });
  inflight = (async () => {
    try {
      const status = updatesNativeAvailable()
        ? await invoke<UpdateStatus>("update_check")
        : await checkInBrowser();
      const checkedAt = Date.now();
      writeCachedCheck(status, checkedAt);
      publish({ status, error: null, checking: false, checkedAt });
    } catch (error) {
      publish({
        status: state.status,
        error: errorText(error),
        checking: false,
        checkedAt: Date.now(),
      });
    } finally {
      inflight = null;
    }
    return state;
  })();
  return inflight;
}

// ---------------------------------------------------------------------------
// banner dismissal (per version: a newer release banners again)

export function dismissedVersion(
  storage: Pick<Storage, "getItem"> | undefined = safeStorage(),
): string | null {
  try {
    return storage?.getItem(DISMISSED_KEY) ?? null;
  } catch {
    return null;
  }
}

export function dismissUpdate(
  version: string,
  storage: Pick<Storage, "setItem"> | undefined = safeStorage(),
): void {
  try {
    storage?.setItem(DISMISSED_KEY, version);
  } catch {
    // Private mode etc.: the banner simply returns next launch.
  }
}

function safeStorage(): Storage | undefined {
  try {
    return typeof window !== "undefined" ? window.localStorage : undefined;
  } catch {
    return undefined;
  }
}

/** Whether the banner should show for this status right now. */
export function bannerVisible(
  status: UpdateStatus | null,
  dismissed: string | null = dismissedVersion(),
): boolean {
  return Boolean(
    status?.updateAvailable && status.latestVersion && status.latestVersion !== dismissed,
  );
}

// ---------------------------------------------------------------------------
// install + restart (desktop shell only)

export async function installUpdate(
  onProgress?: (progress: UpdateProgress) => void,
): Promise<InstallOutcome> {
  if (!updatesNativeAvailable()) {
    throw new Error(
      "Installing an update needs the rally desktop app; the browser preview cannot replace it.",
    );
  }
  let unlisten: (() => void) | undefined;
  if (onProgress) {
    unlisten = await listen<UpdateProgress>("rally-update-progress", (event) => {
      onProgress(event.payload);
    }).catch(() => undefined);
  }
  try {
    return await invoke<InstallOutcome>("update_install");
  } catch (error) {
    throw new Error(errorText(error));
  } finally {
    unlisten?.();
  }
}

export async function restartIntoUpdate(): Promise<void> {
  if (!updatesNativeAvailable()) {
    throw new Error("Restarting into an update needs the rally desktop app.");
  }
  try {
    await invoke("update_restart");
  } catch (error) {
    throw new Error(errorText(error));
  }
}
