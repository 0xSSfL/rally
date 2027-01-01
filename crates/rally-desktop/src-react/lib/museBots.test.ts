import { describe, expect, it } from "vitest";

import {
  MockMuseTransport,
  initialTaskState,
  looksLikeSecret,
  validateDispatch,
  type MuseBot,
} from "./museBots";

const bot = (status: MuseBot["status"]): MuseBot => ({
  id: "b1",
  name: "Researcher",
  role: "Clipping",
  status,
  sample: true,
  quota: { usedFraction: null, resetsAt: null },
  networkId: null,
  peerCount: 0,
  memoryNotes: 0,
  skillCount: 0,
  scheduleCount: 0,
  lastActivityAt: null,
});

describe("museBots guardrails", () => {
  it("rejects pasted secrets", () => {
    expect(looksLikeSecret("cookie: abc123")).toBe(true);
    expect(looksLikeSecret("session=xyz")).toBe(true);
    expect(looksLikeSecret("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart")).toBe(true);
    expect(looksLikeSecret("sk-proj-1234567890abcdefghij")).toBe(true);
    expect(looksLikeSecret("https://example.com/invite?token=abc123")).toBe(true);
    expect(looksLikeSecret("a".repeat(30) + "1".repeat(15))).toBe(true);
    expect(looksLikeSecret("clip the raid moment")).toBe(false);
    expect(validateDispatch(bot("ready"), "token: hunter2")).toMatch(/secret/);
  });

  it("queues at the usage limit instead of rotating accounts", () => {
    expect(initialTaskState(bot("limit-reached"))).toBe("queued");
    expect(initialTaskState(bot("ready"))).toBe("running");
  });

  it("blocks dispatch to unconnected bots", () => {
    expect(validateDispatch(bot("not-connected"), "hi")).toMatch(/not connected/);
    expect(validateDispatch(bot("ready"), "  ")).toMatch(/Write the task/);
    expect(validateDispatch(bot("ready"), "find the best moment")).toBeNull();
    expect(validateDispatch(bot("ready"), "please review this long brief ".repeat(12))).toBeNull();
    expect(validateDispatch(bot("connecting"), "hi")).toMatch(/connecting/);
  });
});

describe("MockMuseTransport", () => {
  it("labels every bot as sample data", async () => {
    const transport = new MockMuseTransport();
    const bots = await transport.listBots();
    expect(bots.length).toBeGreaterThan(1);
    expect(bots.every((entry) => entry.sample)).toBe(true);
  });

  it("dispatches, gates consequential work on approval, and resolves it", async () => {
    const transport = new MockMuseTransport();
    const plain = await transport.dispatch("sample-researcher", "find the best raid moment");
    expect(plain.state).toBe("done");
    expect(plain.result).toMatch(/Mock result/);

    const gated = await transport.dispatch("sample-researcher", "publish the clip");
    expect(gated.state).toBe("waiting-approval");
    const decided = await transport.decideApproval(gated.id, false);
    expect(decided.state).toBe("failed");
  });

  it("queues work for a limit-reached bot with an honest reason", async () => {
    const transport = new MockMuseTransport();
    const task = await transport.dispatch("sample-producer", "render the intro");
    expect(task.state).toBe("queued");
    expect(task.result).toMatch(/Not rotated/);
  });

  it("invites peers by name and refuses secret-shaped invites", async () => {
    const transport = new MockMuseTransport();
    const peer = await transport.invitePeer("sample-researcher", "New Peer");
    expect(peer.state).toBe("invited");
    await expect(
      transport.invitePeer("sample-researcher", "cookie: abc"),
    ).rejects.toThrow(/secret/);
  });

  it("approval at the usage limit resolves to queued, not a dead end", async () => {
    const transport = new MockMuseTransport();
    const gated = await transport.dispatch("sample-producer", "publish the intro");
    expect(gated.state).toBe("waiting-approval");
    const decided = await transport.decideApproval(gated.id, true);
    expect(decided.state).toBe("queued");
    await expect(transport.invitePeer("nope", "Peer")).rejects.toThrow(/Unknown bot/);
  });

  it("mock dispatch round-trip stays fast (prototype benchmark)", async () => {
    const transport = new MockMuseTransport();
    const started = performance.now();
    for (let i = 0; i < 100; i += 1) {
      await transport.dispatch("sample-researcher", `task ${i}`);
    }
    const perDispatch = (performance.now() - started) / 100;
    expect(perDispatch).toBeLessThan(5);
  });
});
