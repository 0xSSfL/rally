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
 * One shared check feeds both the update popup and Settings → Updates,
 * so opening Settings does not re-hit GitHub; "Check now" forces a fresh
 * lookup. A failed background check is silent (no popup); the error is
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
  /** The release carries a `SHA256SUMS` at the exact expected URL. */
  hasChecksums: boolean;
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
  // Build metadata is ignored for precedence (semver) but still validated:
  // the tag is interpolated into URLs and the copyable install command, so
  // no part of it may carry shell/awk/URL metacharacters. A tampered cache
  // entry like v9.9.9+' ; id ; echo ' must not parse as a version.
  const [withoutBuild = "", ...buildParts] = trimmed.split("+");
  if (buildParts.length > 0) {
    const build = buildParts.join("+");
    if (build.split(".").some((id) => !/^[0-9A-Za-z-]+$/.test(id))) return null;
  }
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

/** The release asset for a kind (mirrors the Rust naming contract). */
export function assetNameFor(kind: InstallKind, tag: string): string {
  const ext = kind === "deb" ? "deb" : kind === "rpm" ? "rpm" : "AppImage";
  return `rally-desktop-${tag}-linux-x64.${ext}`;
}

export function expectedAssetUrl(tag: string, name: string): string {
  return `${DOWNLOAD_PREFIX}/${tag}/${name}`;
}

/**
 * The copyable user-run command for kinds the app must not install
 * itself, rebuilt from tag + kind only (never taken from a payload or
 * the cache). It verifies exactly this package's `SHA256SUMS` entry:
 * `sha256sum -c SHA256SUMS --ignore-missing` can pass on other files'
 * entries alone when the package's line is absent, so the one line
 * whose filename field is exactly the asset is extracted and checked —
 * no matching line makes sha256sum fail, and `curl --fail` keeps an
 * HTTP error page from being saved as the package.
 */
export function installCommandFor(kind: InstallKind, tag: string): string | null {
  if (kind === "appimage") return null;
  // Defence in depth: never interpolate an unvalidated tag into shell.
  if (parseVersion(tag) === null) return null;
  const name = assetNameFor(kind, tag);
  const download =
    `curl --fail -LO '${expectedAssetUrl(tag, name)}' && ` +
    `curl --fail -LO '${expectedAssetUrl(tag, "SHA256SUMS")}' && ` +
    `awk '$2 == "${name}" || $2 == "*${name}"' SHA256SUMS | sha256sum -c -`;
  switch (kind) {
    case "deb":
      return `${download} && sudo apt install './${name}'`;
    case "rpm":
      return `${download} && sudo dnf install './${name}'`;
    case "manual":
      return `${download} && chmod +x '${name}'`;
  }
}

/** Asset sizes beyond this are not plausible rally downloads (mirrors Rust). */
export const MAX_ASSET_BYTES = 2 * 1024 * 1024 * 1024;

export function saneAssetSize(size: unknown): number | null {
  return typeof size === "number" && Number.isFinite(size) && size > 0 && size <= MAX_ASSET_BYTES
    ? size
    : null;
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
  const assetName = assetNameFor("manual", tag);
  const assets = Array.isArray(record.assets) ? (record.assets as GitHubAsset[]) : [];
  const asset = assets.find((item) => item.name === assetName);
  const sums = assets.find((item) => item.name === "SHA256SUMS");
  const assetUrl = expectedAssetUrl(tag, assetName);
  const assetOk = asset?.browser_download_url === assetUrl;
  const sumsOk = sums?.browser_download_url === expectedAssetUrl(tag, "SHA256SUMS");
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
    assetSize: saneAssetSize(asset?.size),
    assetUrl: assetOk ? assetUrl : null,
    installCommand:
      updateAvailable && assetOk && sumsOk ? installCommandFor("manual", tag) : null,
    hasChecksums: sumsOk,
    canInstallInApp: false,
    message: updateAvailable
      ? "Browser preview: this check is real, but installing needs the rally desktop " +
        "app (AppImage installs update in place; .deb/.rpm get a verified install " +
        "command). Download the AppImage below, or open rally desktop and use " +
        "Settings → Updates."
      : null,
  };
}

/**
 * Error text for a non-success GitHub response. A rate limit is only
 * claimed when the response evidences one (HTTP 429, or 403 with
 * `x-ratelimit-remaining: 0` / a `retry-after`); the reset time quoted
 * is GitHub's own header, never a guessed wait. 401 is a token problem,
 * not a rate limit. Mirrors `github_error` in the Rust shell; the
 * browser preview has no token to suggest setting here.
 */
export function githubCheckError(
  status: number,
  headers: Pick<Headers, "get">,
  now: number = Date.now(),
): string {
  if (status === 404) return `No rally release is published yet. See ${RELEASES_PAGE}.`;
  if (status === 401) {
    return "GitHub returned HTTP 401 (unauthorized) for the update check. Try again later.";
  }
  const remaining = headers.get("x-ratelimit-remaining");
  const retryAfter = headers.get("retry-after");
  const evidenced = status === 429 || (status === 403 && (remaining === "0" || retryAfter));
  if (evidenced) {
    const resetSeconds = Number(headers.get("x-ratelimit-reset"));
    if (Number.isFinite(resetSeconds) && resetSeconds * 1000 > now) {
      const when = new Date(resetSeconds * 1000).toLocaleString();
      return `GitHub's API rate limit is reached for this address. It resets at ${when}; check again after that.`;
    }
    if (retryAfter && /^\d+$/.test(retryAfter)) {
      return `GitHub's API rate limit is reached for this address. GitHub asked to retry after ${retryAfter} seconds.`;
    }
    if (retryAfter) {
      return `GitHub's API rate limit is reached for this address. GitHub asked to retry after ${retryAfter}.`;
    }
    return "GitHub's API rate limit is reached for this address. Wait, then check again.";
  }
  if (status === 403) {
    return (
      "GitHub returned HTTP 403 for the update check, without rate-limit headers, " +
      "so this does not look like the API rate limit. Try again later."
    );
  }
  return `Could not check for updates: GitHub returned HTTP ${status}. Try again in a few minutes.`;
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
  if (!response.ok) {
    throw new Error(githubCheckError(response.status, response.headers));
  }
  return statusFromGitHubRelease(await response.json());
}

function errorText(error: unknown): string {
  if (typeof error === "string" && error.length > 0) return error;
  if (error instanceof Error && error.message) return error.message;
  return "Could not check for updates. Try again in a few minutes.";
}

// ---------------------------------------------------------------------------
// shared check state (popup + Settings)

export interface UpdateCheckState {
  status: UpdateStatus | null;
  error: string | null;
  checking: boolean;
  /** Epoch ms of the last completed check (success or failure). */
  checkedAt: number | null;
  /**
   * The update installed this session, if any. Shared so the popup
   * hides and Settings keeps the restart path even after remounting;
   * the running process is still the old version until restart, and a
   * second install this session is refused (here and in the shell).
   */
  installed: InstallOutcome | null;
}

let state: UpdateCheckState = {
  status: null,
  error: null,
  checking: false,
  checkedAt: null,
  installed: null,
};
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

/** React view of the shared check state (popup + Settings). */
export function useUpdateCheck(): UpdateCheckState {
  return useSyncExternalStore(subscribeUpdateCheck, updateCheckState, updateCheckState);
}

interface CachedCheck {
  checkedAt: number;
  status: UpdateStatus;
}

const INSTALL_KINDS: InstallKind[] = ["appimage", "deb", "rpm", "manual"];

/**
 * Rebuild a status from the only cached fields that may be trusted —
 * the release tag and the install kind — or reject it. localStorage is
 * writable by anything in the webview, so cached URLs and the cached
 * install command are never used as stored: the asset name/URL, the
 * release page, the command, and the install eligibility are all
 * reconstructed exactly from tag + kind, and the message is rebuilt
 * from the same facts. A cached download URL that is not the exact
 * expected one drops the download (and the command / in-app install)
 * instead of being "fixed up" into a trusted-looking one.
 */
export function sanitizeCachedStatus(
  raw: unknown,
  currentVersion: string = GUI_VERSION,
): UpdateStatus | null {
  if (!raw || typeof raw !== "object") return null;
  const cached = raw as Record<string, unknown>;
  const tag = typeof cached.tag === "string" ? cached.tag : null;
  if (!tag || parseVersion(tag) === null) return null;
  if (cached.currentVersion !== currentVersion) return null;
  const kind = INSTALL_KINDS.find((k) => k === cached.installKind);
  if (!kind || typeof cached.hasChecksums !== "boolean") return null;
  const latestVersion = tag.replace(/^v/, "");
  const updateAvailable = compareVersions(latestVersion, currentVersion) === 1;
  const assetName = assetNameFor(kind, tag);
  const assetUrl =
    cached.assetUrl === expectedAssetUrl(tag, assetName)
      ? expectedAssetUrl(tag, assetName)
      : null;
  const hasChecksums = cached.hasChecksums;
  const assetSize = saneAssetSize(cached.assetSize);
  const installPath =
    typeof cached.installPath === "string" && cached.installPath.startsWith("/")
      ? cached.installPath
      : null;
  const canInstallInApp = Boolean(
    updateAvailable && kind === "appimage" && assetUrl && hasChecksums && assetSize,
  );
  const installCommand =
    updateAvailable && kind !== "appimage" && assetUrl && hasChecksums
      ? installCommandFor(kind, tag)
      : null;
  const notes =
    typeof cached.releaseNotes === "string" && cached.releaseNotes.trim().length > 0
      ? cached.releaseNotes.trim().slice(0, 4000)
      : null;
  const publishedAt =
    typeof cached.publishedAt === "string" && !Number.isNaN(Date.parse(cached.publishedAt))
      ? cached.publishedAt
      : null;
  let message: string | null = null;
  if (updateAvailable) {
    if (!assetUrl) {
      message =
        "The cached check did not carry a verified download URL. Use Check now " +
        "for a fresh result.";
    } else if (!hasChecksums) {
      message =
        `Release ${tag} has no SHA256SUMS at the expected URL, so rally cannot ` +
        "verify a download and will not install it automatically. Get it from " +
        "the release page instead.";
    } else if (kind === "appimage" && !assetSize) {
      message =
        `Release ${tag} reports an implausible size for ${assetName}, so rally ` +
        "will not install it automatically. Get it from the release page instead.";
    } else if (kind === "deb" || kind === "rpm") {
      message =
        "rally never runs sudo itself. Run this command in your terminal; it " +
        "downloads the package, verifies it against SHA256SUMS, then installs it.";
    } else if (kind === "manual" && installPath) {
      message =
        "This copy was not installed as an AppImage or system package (a dev " +
        "build, for example), so rally cannot replace it in place. Download " +
        "the AppImage, verify it, and run that instead.";
    } else if (kind === "manual") {
      message =
        "Browser preview: this check is real, but installing needs the rally " +
        "desktop app (AppImage installs update in place; .deb/.rpm get a " +
        "verified install command). Download the AppImage below, or open " +
        "rally desktop and use Settings → Updates.";
    }
  }
  return {
    currentVersion,
    latestVersion,
    tag,
    releaseUrl: `${RELEASES_PAGE}/tag/${tag}`,
    releaseNotes: notes,
    publishedAt,
    updateAvailable,
    installKind: kind,
    installPath,
    assetName,
    assetSize,
    assetUrl,
    installCommand,
    hasChecksums,
    canInstallInApp,
    message,
  };
}

/** A cached check is reusable only while fresh, for this exact build,
 * and after {@link sanitizeCachedStatus} reconstruction. */
export function freshCachedCheck(
  cached: CachedCheck | null,
  now: number,
  currentVersion: string = GUI_VERSION,
): CachedCheck | null {
  if (!cached || typeof cached.checkedAt !== "number" || !cached.status) return null;
  if (now - cached.checkedAt > CHECK_CACHE_MS || cached.checkedAt > now) return null;
  const status = sanitizeCachedStatus(cached.status, currentVersion);
  if (!status) return null;
  return { checkedAt: cached.checkedAt, status };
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
 * `force`, a completed check is reused (the popup checks once per
 * launch, Settings shows that result until "Check now"), and a fresh
 * cached check from a previous launch is reused instead of hitting
 * GitHub on every start.
 */
interface InstallInfo {
  installKind: InstallKind;
  installPath: string | null;
}

/**
 * A cached status describes the install as it was when cached. In the
 * shell, confirm the kind and path still match this copy (AppImage
 * moved, package installed since) with a no-network probe; a mismatch
 * or a failed probe means the cache is stale and a fresh check runs.
 * The browser preview is always a manual install with no path.
 */
async function cachedStillApplies(status: UpdateStatus): Promise<boolean> {
  if (!updatesNativeAvailable()) {
    return status.installKind === "manual" && status.installPath === null;
  }
  try {
    const info = await invoke<InstallInfo>("update_install_info");
    return info.installKind === status.installKind && info.installPath === status.installPath;
  } catch {
    return false;
  }
}

export function checkForUpdates(force = false): Promise<UpdateCheckState> {
  if (inflight) return inflight;
  if (!force && state.checkedAt !== null) return Promise.resolve(state);
  publish({ ...state, checking: true });
  inflight = (async () => {
    try {
      if (!force) {
        const cached = readCachedCheck();
        if (cached && (await cachedStillApplies(cached.status))) {
          publish({
            ...state,
            status: cached.status,
            error: null,
            checking: false,
            checkedAt: cached.checkedAt,
          });
          return state;
        }
      }
      const status = updatesNativeAvailable()
        ? await invoke<UpdateStatus>("update_check")
        : await checkInBrowser();
      const checkedAt = Date.now();
      writeCachedCheck(status, checkedAt);
      publish({ ...state, status, error: null, checking: false, checkedAt });
    } catch (error) {
      publish({
        ...state,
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
// popup dismissal (per version: a newer release pops up again)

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
    // Private mode etc.: the popup simply returns next launch.
  }
  // The banner subscribes to the flow store; without this it would keep
  // showing until an unrelated rerender after "Later" in the popup.
  publishFlow();
}

function safeStorage(): Storage | undefined {
  try {
    return typeof window !== "undefined" ? window.localStorage : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Whether the popup should show for this status right now. An update
 * already installed this session never pops up again (the restart path
 * lives in Settings → Updates); a still-newer release does.
 */
export function updatePopupVisible(
  status: UpdateStatus | null,
  dismissed: string | null = dismissedVersion(),
  installed: InstallOutcome | null = state.installed,
): boolean {
  if (!status?.updateAvailable || !status.latestVersion) return false;
  if (status.latestVersion === dismissed) return false;
  if (installed && (compareVersions(installed.version, status.latestVersion) ?? -1) >= 0) {
    return false;
  }
  return true;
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
  if (state.installed) {
    throw new Error(
      `Rally ${state.installed.version} was already installed this session. ` +
        "Restart rally to run it before installing anything else.",
    );
  }
  let unlisten: (() => void) | undefined;
  if (onProgress) {
    unlisten = await listen<UpdateProgress>("rally-update-progress", (event) => {
      onProgress(event.payload);
    }).catch(() => undefined);
  }
  try {
    const outcome = await invoke<InstallOutcome>("update_install");
    publish({ ...state, installed: outcome });
    return outcome;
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

// ---------------------------------------------------------------------------
// update flow popup (centered modal; Settings keeps status + check)
//
// The flow itself — confirm, download progress, checksum verify,
// ready-to-restart — lives in one centered popup
// (components/UpdateFlowPopup.tsx) instead of buried in Settings.
// Anything that learns an update exists (the banner / notice popup,
// Settings → Updates) opens it through this tiny shared store; the
// popup is mounted once at the root so a download keeps running while
// the user navigates or minimizes it.

let flowOpen = false;
let flowMinimized = false;
let flowInstalling = false;
const flowListeners = new Set<() => void>();

function publishFlow(): void {
  for (const listener of flowListeners) listener();
}

/** Open the popup; reopening while minimized un-minimizes it, so the
 * banner / Settings "Update…" always lands on the live state. */
export function openUpdateFlow(): void {
  if (flowOpen && !flowMinimized) return;
  flowOpen = true;
  flowMinimized = false;
  publishFlow();
}

export function closeUpdateFlow(): void {
  if (!flowOpen && !flowMinimized) return;
  flowOpen = false;
  flowMinimized = false;
  publishFlow();
}

/** Shrink to the progress pill; the download keeps running. */
export function minimizeUpdateFlow(): void {
  if (!flowOpen || flowMinimized) return;
  flowMinimized = true;
  publishFlow();
}

export function updateFlowIsMinimized(): boolean {
  return flowMinimized;
}

export function useUpdateFlowMinimized(): boolean {
  return useSyncExternalStore(subscribeUpdateFlow, updateFlowIsMinimized, updateFlowIsMinimized);
}

/** Mirrored by the popup so Settings can disable "Check now" mid-install. */
export function setUpdateFlowInstalling(installing: boolean): void {
  if (flowInstalling === installing) return;
  flowInstalling = installing;
  publishFlow();
}

export function useUpdateFlowInstalling(): boolean {
  return useSyncExternalStore(
    subscribeUpdateFlow,
    () => flowInstalling,
    () => flowInstalling,
  );
}

export function updateFlowIsOpen(): boolean {
  return flowOpen;
}

export function subscribeUpdateFlow(listener: () => void): () => void {
  flowListeners.add(listener);
  return () => flowListeners.delete(listener);
}

export function useUpdateFlowOpen(): boolean {
  return useSyncExternalStore(subscribeUpdateFlow, updateFlowIsOpen, updateFlowIsOpen);
}

/** Download percent for the progress bar, or null when indeterminate. */
export function progressPercent(progress: UpdateProgress | null): number | null {
  if (!progress || progress.total <= 0) return null;
  if (progress.phase === "verifying" || progress.phase === "installing" || progress.phase === "done") {
    return 100;
  }
  return Math.min(100, Math.max(0, Math.round((progress.downloaded / progress.total) * 100)));
}

export type UpdateFlowPhase =
  | "available"
  | "installing"
  | "ready"
  | "error"
  | "manual"
  | "uptodate";

/**
 * Which face the flow popup shows. An install already running or
 * finished this session always wins over the available/manual faces,
 * so reopening the popup mid-download (or after) lands back on the
 * progress / restart state instead of offering a second install.
 */
export function updateFlowPhase(input: {
  status: UpdateStatus | null;
  installed: InstallOutcome | null;
  installing: boolean;
  installError: string | null;
}): UpdateFlowPhase {
  if (input.installing) return "installing";
  if (input.installed) return "ready";
  if (input.installError) return "error";
  if (!input.status?.updateAvailable) return "uptodate";
  return input.status.canInstallInApp ? "available" : "manual";
}
