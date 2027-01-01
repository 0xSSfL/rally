/**
 * GUI ↔ background-service version handshake.
 *
 * The GUI (rally 0.3.0) attaches to whatever background service is
 * already running, and the service's upstream-compatible `version`
 * (2.3.1) says nothing about which rally build it is — an old service
 * silently lacks newer behaviour (browser fast path, default browser
 * attach, turn metrics). Newer services therefore report a `rally`
 * block on `GET /api/info`: build stamp, handshake revision and the
 * capabilities they provide. This module decides, from that payload
 * alone, whether the attached service is too old for this GUI.
 *
 * The GUI never kills or restarts the service itself: a mismatch shows
 * a banner with the exact update command, and sessions/data survive
 * because `rally upgrade` restarts the service on the new binary.
 */
import type { ServerInfo } from "./api";

/** Handshake revision this GUI requires from the service. */
export const REQUIRED_HANDSHAKE = 1;

/** Service capabilities this GUI depends on. */
export const REQUIRED_CAPABILITIES: readonly string[] = [
  "browser-fast-path",
  "browser-default-attach",
  "turn-metrics",
];

/** Exact command that updates the service and restarts it in place. */
export const SERVICE_UPDATE_COMMAND = "rally upgrade";
/** When the binary is already new but the old process still runs. */
export const SERVICE_RESTART_COMMAND = "rally service restart";

declare const __RALLY_GUI_VERSION__: string | undefined;
declare const __RALLY_GUI_BUILD__: string | undefined;

/** This GUI's rally version (package.json, stamped by vite `define`). */
export const GUI_VERSION: string =
  typeof __RALLY_GUI_VERSION__ === "string" && __RALLY_GUI_VERSION__
    ? __RALLY_GUI_VERSION__
    : "0.0.0";

/** This GUI's build stamp (`0.3.0+abc1234`), when the build recorded one. */
export const GUI_BUILD: string | undefined =
  typeof __RALLY_GUI_BUILD__ === "string" && __RALLY_GUI_BUILD__ ? __RALLY_GUI_BUILD__ : undefined;

/** Parse `1.2.3`, `v1.2.3+abc1234`, `1.2.3-beta.1` → [1, 2, 3]; else null. */
export function parseVersion(value: string | undefined | null): [number, number, number] | null {
  if (!value) return null;
  const match = /^v?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(value.trim());
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

/** -1 / 0 / 1, or null when either side is unparseable. */
export function compareVersions(
  a: string | undefined | null,
  b: string | undefined | null,
): number | null {
  const left = parseVersion(a);
  const right = parseVersion(b);
  if (!left || !right) return null;
  for (let i = 0; i < 3; i += 1) {
    if (left[i] !== right[i]) return left[i] < right[i] ? -1 : 1;
  }
  return 0;
}

export type ServiceAssessment =
  | {
      status: "ok";
      serviceBuild?: string;
      capabilities: string[];
    }
  | {
      /** No usable payload (unreachable/starting): the connection banner owns this. */
      status: "unknown";
    }
  | {
      status: "mismatch";
      /** Human-readable reasons, newest-service wording, for the banner. */
      reasons: string[];
      serviceBuild?: string;
      serviceVersion?: string;
      missingCapabilities: string[];
      updateCommand: string;
      restartCommand: string;
    };

/**
 * Assess a `GET /api/info` payload against this GUI. `guiVersion` is
 * injectable for tests; production uses the stamped {@link GUI_VERSION}.
 */
export function assessService(
  info: ServerInfo | null | undefined,
  guiVersion: string = GUI_VERSION,
): ServiceAssessment {
  if (!info || typeof info.version !== "string" || info.version.length === 0) {
    return { status: "unknown" };
  }
  const rally = info.rally;
  if (!rally || typeof rally !== "object") {
    return {
      status: "mismatch",
      reasons: [
        "The running background service predates the version handshake, so this GUI cannot verify it supports the current browser and metrics features.",
      ],
      serviceVersion: info.version,
      missingCapabilities: [...REQUIRED_CAPABILITIES],
      updateCommand: SERVICE_UPDATE_COMMAND,
      restartCommand: SERVICE_RESTART_COMMAND,
    };
  }

  const reasons: string[] = [];
  const capabilities = Array.isArray(rally.capabilities)
    ? rally.capabilities.filter((cap): cap is string => typeof cap === "string")
    : [];
  const missingCapabilities = REQUIRED_CAPABILITIES.filter((cap) => !capabilities.includes(cap));

  if (typeof rally.handshake !== "number" || rally.handshake < REQUIRED_HANDSHAKE) {
    reasons.push(
      `The background service speaks handshake ${typeof rally.handshake === "number" ? rally.handshake : "unknown"}, this GUI requires ${REQUIRED_HANDSHAKE}.`,
    );
  }
  if (missingCapabilities.length > 0) {
    reasons.push(
      `The background service is missing capabilities this GUI needs: ${missingCapabilities.join(", ")}.`,
    );
  }
  // Build stamps look like `0.3.0+abc1234`; only the release part is
  // comparable, and only an older release is a problem — a newer
  // service with the required capabilities is fine.
  const buildOrder = compareVersions(rally.build, guiVersion);
  if (buildOrder !== null && buildOrder < 0) {
    reasons.push(
      `The background service is rally ${rally.build}, older than this GUI (${guiVersion}).`,
    );
  }

  if (reasons.length > 0) {
    return {
      status: "mismatch",
      reasons,
      serviceBuild: rally.build,
      serviceVersion: info.version,
      missingCapabilities,
      updateCommand: SERVICE_UPDATE_COMMAND,
      restartCommand: SERVICE_RESTART_COMMAND,
    };
  }
  return { status: "ok", serviceBuild: rally.build, capabilities };
}
