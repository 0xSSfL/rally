import { describe, expect, it } from "vitest";

import {
  bannerVisible,
  CHECK_CACHE_MS,
  compareVersions,
  dismissUpdate,
  dismissedVersion,
  formatBytes,
  freshCachedCheck,
  statusFromGitHubRelease,
} from "./updates";

describe("compareVersions", () => {
  it("orders releases and ignores build metadata", () => {
    expect(compareVersions("0.4.0", "0.3.0")).toBe(1);
    expect(compareVersions("v0.3.0", "0.3.0")).toBe(0);
    expect(compareVersions("0.3.0+abc1234", "0.3.0")).toBe(0);
    expect(compareVersions("0.2.9", "0.3.0")).toBe(-1);
  });

  it("orders pre-releases before their release, numerically", () => {
    expect(compareVersions("0.4.0-beta.1", "0.4.0")).toBe(-1);
    expect(compareVersions("0.4.0-beta.2", "0.4.0-beta.10")).toBe(-1);
    expect(compareVersions("0.4.0-beta", "0.4.0-alpha.1")).toBe(1);
  });

  it("rejects non-versions", () => {
    expect(compareVersions("nightly", "0.3.0")).toBeNull();
    expect(compareVersions("0.3", "0.3.0")).toBeNull();
  });
});

const release = (tag: string, assetUrl?: string) => ({
  tag_name: tag,
  html_url: `https://github.com/0xSSfL/rally/releases/tag/${tag}`,
  body: "Faster threads.",
  published_at: "2027-01-01T00:00:00Z",
  assets: [
    {
      name: `rally-desktop-${tag}-linux-x64.AppImage`,
      browser_download_url:
        assetUrl ??
        `https://github.com/0xSSfL/rally/releases/download/${tag}/rally-desktop-${tag}-linux-x64.AppImage`,
      size: 84_081_144,
    },
    {
      name: "SHA256SUMS",
      browser_download_url: `https://github.com/0xSSfL/rally/releases/download/${tag}/SHA256SUMS`,
      size: 716,
    },
  ],
});

describe("statusFromGitHubRelease", () => {
  it("reports an available update with a verified download command", () => {
    const status = statusFromGitHubRelease(release("v0.4.0"), "0.3.0");
    expect(status.updateAvailable).toBe(true);
    expect(status.latestVersion).toBe("0.4.0");
    expect(status.currentVersion).toBe("0.3.0");
    expect(status.canInstallInApp).toBe(false);
    expect(status.assetName).toBe("rally-desktop-v0.4.0-linux-x64.AppImage");
    expect(status.installCommand).toContain("sha256sum -c SHA256SUMS --ignore-missing");
    expect(status.message).toContain("Browser preview");
  });

  it("reports no update for the current or an older release", () => {
    expect(statusFromGitHubRelease(release("v0.3.0"), "0.3.0").updateAvailable).toBe(false);
    expect(statusFromGitHubRelease(release("v0.2.0"), "0.3.0").updateAvailable).toBe(false);
    expect(statusFromGitHubRelease(release("v0.3.0"), "0.3.0").installCommand).toBeNull();
  });

  it("drops download URLs that are not the exact release URL", () => {
    const status = statusFromGitHubRelease(
      release("v0.4.0", "https://example.invalid/rally-desktop-v0.4.0-linux-x64.AppImage"),
      "0.3.0",
    );
    expect(status.assetUrl).toBeNull();
    expect(status.installCommand).toBeNull();
    expect(status.releaseUrl).toBe("https://github.com/0xSSfL/rally/releases/tag/v0.4.0");
  });

  it("throws on a release without a version tag", () => {
    expect(() => statusFromGitHubRelease({ tag_name: "nightly" }, "0.3.0")).toThrow();
    expect(() => statusFromGitHubRelease(null, "0.3.0")).toThrow();
  });
});

describe("banner dismissal", () => {
  it("hides only the dismissed version", () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
    };
    const status = statusFromGitHubRelease(release("v0.4.0"), "0.3.0");
    expect(bannerVisible(status, dismissedVersion(storage))).toBe(true);
    dismissUpdate("0.4.0", storage);
    expect(bannerVisible(status, dismissedVersion(storage))).toBe(false);
    const newer = statusFromGitHubRelease(release("v0.5.0"), "0.3.0");
    expect(bannerVisible(newer, dismissedVersion(storage))).toBe(true);
    expect(bannerVisible(null, null)).toBe(false);
  });
});

describe("freshCachedCheck", () => {
  const status = statusFromGitHubRelease(release("v0.4.0"), "0.3.0");
  const now = 1_800_000_000_000;

  it("reuses a fresh check for the same build", () => {
    const cached = { checkedAt: now - 60_000, status };
    expect(freshCachedCheck(cached, now, "0.3.0")).toBe(cached);
  });

  it("rejects stale, future, and other-build checks", () => {
    expect(
      freshCachedCheck({ checkedAt: now - CHECK_CACHE_MS - 1, status }, now, "0.3.0"),
    ).toBeNull();
    expect(freshCachedCheck({ checkedAt: now + 1, status }, now, "0.3.0")).toBeNull();
    expect(freshCachedCheck({ checkedAt: now, status }, now, "0.4.0")).toBeNull();
    expect(freshCachedCheck(null, now, "0.3.0")).toBeNull();
  });
});

describe("formatBytes", () => {
  it("formats asset sizes", () => {
    expect(formatBytes(84_081_144)).toBe("80.2 MB");
    expect(formatBytes(5_821_720)).toBe("5.6 MB");
    expect(formatBytes(0)).toBeNull();
    expect(formatBytes(null)).toBeNull();
  });
});
