import { describe, expect, it } from "vitest";

import { assessService, compareVersions, parseVersion } from "./serviceVersion";

const GUI = "0.3.0";
const ALL_CAPS = ["browser-fast-path", "browser-default-attach", "turn-metrics"];

describe("parseVersion / compareVersions", () => {
  it("parses release, build-stamped and prerelease versions", () => {
    expect(parseVersion("0.3.0")).toEqual([0, 3, 0]);
    expect(parseVersion("0.3.0+abc1234")).toEqual([0, 3, 0]);
    expect(parseVersion("v2.3.1")).toEqual([2, 3, 1]);
    expect(parseVersion("unknown")).toBeNull();
    expect(parseVersion(undefined)).toBeNull();
  });

  it("compares by release part only", () => {
    expect(compareVersions("0.2.9+zzz", "0.3.0")).toBe(-1);
    expect(compareVersions("0.3.0+abc", "0.3.0")).toBe(0);
    expect(compareVersions("0.4.0", "0.3.0")).toBe(1);
    expect(compareVersions("dev", "0.3.0")).toBeNull();
  });
});

describe("assessService", () => {
  it("flags an old service with no rally handshake block (v0.3.0-era payload)", () => {
    // Exactly what an older background service answers: upstream version
    // and pid, no rally identity — indistinguishable by version alone.
    const assessment = assessService(
      { version: "2.3.1", pid: 4242, hostname: "box", urls: ["http://127.0.0.1:4096"] },
      GUI,
    );
    expect(assessment.status).toBe("mismatch");
    if (assessment.status === "mismatch") {
      expect(assessment.missingCapabilities).toEqual(ALL_CAPS);
      expect(assessment.updateCommand).toBe("rally upgrade");
      expect(assessment.restartCommand).toBe("rally service restart");
      expect(assessment.reasons.join(" ")).toContain("predates the version handshake");
    }
  });

  it("accepts a current service reporting build, handshake and capabilities", () => {
    const assessment = assessService(
      {
        version: "2.3.1",
        pid: 4242,
        rally: { build: "0.3.0+abc1234", version: "2.3.1", handshake: 1, capabilities: ALL_CAPS },
      },
      GUI,
    );
    expect(assessment).toEqual({
      status: "ok",
      serviceBuild: "0.3.0+abc1234",
      capabilities: ALL_CAPS,
    });
  });

  it("accepts a newer service and an unstamped dev build with capabilities", () => {
    expect(
      assessService(
        { version: "2.4.0", rally: { build: "0.4.0+def", handshake: 1, capabilities: ALL_CAPS } },
        GUI,
      ).status,
    ).toBe("ok");
    expect(
      assessService(
        { version: "2.3.1", rally: { handshake: 1, capabilities: ALL_CAPS } },
        GUI,
      ).status,
    ).toBe("ok");
  });

  it("flags missing capabilities and an older build release", () => {
    const assessment = assessService(
      {
        version: "2.3.1",
        rally: { build: "0.2.0+old", handshake: 1, capabilities: ["turn-metrics"] },
      },
      GUI,
    );
    expect(assessment.status).toBe("mismatch");
    if (assessment.status === "mismatch") {
      expect(assessment.missingCapabilities).toEqual([
        "browser-fast-path",
        "browser-default-attach",
      ]);
      expect(assessment.reasons.join(" ")).toContain("older than this GUI");
      expect(assessment.serviceBuild).toBe("0.2.0+old");
    }
  });

  it("flags a handshake revision below the required one", () => {
    const assessment = assessService(
      { version: "2.3.1", rally: { build: "0.3.0+x", handshake: 0, capabilities: ALL_CAPS } },
      GUI,
    );
    expect(assessment.status).toBe("mismatch");
  });

  it("stays unknown (no double warning) when the service did not answer", () => {
    expect(assessService({}, GUI).status).toBe("unknown");
    expect(assessService(undefined, GUI).status).toBe("unknown");
    expect(assessService(null, GUI).status).toBe("unknown");
  });
});
