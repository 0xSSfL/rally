// @ts-expect-error node types are not part of the browser tsconfig; vitest runs this in node
import { readFileSync } from "node:fs";

import { describe, expect, it, vi } from "vitest";

import type { MessageInfo } from "../lib/api";
import { normalizeToolPart, planTurnBlocks } from "../lib/toolpart";
import { deriveTurnMetrics } from "../lib/turnMetrics";
import {
  rawToolPayload,
  resolveTurnRunning,
  segmentTurnBlocks,
  storedFileHref,
  turnActivityLabel,
  workedForLabel,
} from "./chat";

function assistant(id: string, content: MessageInfo["content"], completed?: number): MessageInfo {
  return {
    id,
    type: "assistant",
    content,
    time: { created: 1_000, completed },
  };
}

describe("segmentTurnBlocks", () => {
  it("folds narration + activity, keeps the final answer and actions visible", () => {
    const messages: MessageInfo[] = [
      { id: "u1", type: "user", text: "go", time: { created: 0 } },
      assistant(
        "a1",
        [
          { type: "text", text: "Checking the files first." },
          {
            type: "tool",
            id: "t1",
            name: "read",
            state: { status: "completed", input: { filePath: "a.ts" }, content: [] },
          } as never,
        ],
        2_000,
      ),
      assistant("a2", [{ type: "text", text: "All done." }], 66_000),
    ];
    const segments = segmentTurnBlocks(planTurnBlocks(messages));
    expect(segments.map((segment) => segment.kind)).toEqual(["block", "turn"]);
    const turn = segments[1]!;
    if (turn.kind !== "turn") throw new Error("expected a turn");
    expect(turn.running).toBe(false);
    // Narration and the tool group fold; final text + actions do not.
    const folded = turn.blocks.filter((block) => turn.workKeys.has(block.key));
    expect(folded.map((block) => block.kind)).toEqual(["assistant-part", "tool-group"]);
    const visible = turn.blocks.filter((block) => !turn.workKeys.has(block.key));
    expect(visible.map((block) => block.kind)).toEqual(["assistant-part", "assistant-actions"]);
    expect(turn.finalKey).toBe(visible[0]!.key);
    expect(turn.startedAt).toBe(1_000);
    expect(turn.completedAt).toBe(66_000);
  });

  it("a lone final answer has no work to fold; a running tool marks the turn running", () => {
    const lone = segmentTurnBlocks(
      planTurnBlocks([assistant("a1", [{ type: "text", text: "Hi." }], 2_000)]),
    );
    expect(lone[0]?.kind).toBe("turn");
    if (lone[0]?.kind === "turn") expect(lone[0].workKeys.size).toBe(0);

    const running = segmentTurnBlocks(
      planTurnBlocks([
        assistant("a1", [
          {
            type: "tool",
            id: "t1",
            name: "websearch",
            state: { status: "running", input: { query: "rally" } },
          } as never,
        ]),
      ]),
    );
    if (running[0]?.kind === "turn") {
      expect(running[0].running).toBe(true);
      expect(running[0].finalKey).toBeNull();
    } else {
      throw new Error("expected a turn");
    }
  });

  it("tool-then-final settles even if an earlier tool status is stale-running", () => {
    const segments = segmentTurnBlocks(
      planTurnBlocks([
        { id: "u1", type: "user", text: "open youtube", time: { created: 0 } },
        assistant(
          "a1",
          [
            { type: "text", text: "Opening YouTube now." },
            {
              type: "tool",
              id: "t1",
              name: "execute",
              state: { status: "running", input: { code: "tools.browser.tabs.open(...)" } },
            } as never,
          ],
          5_000,
        ),
        assistant("a2", [{ type: "text", text: "[YouTube](https://www.youtube.com/) is open." }], 68_000),
      ]),
    );
    const turn = segments[1]!;
    if (turn.kind !== "turn") throw new Error("expected a turn");
    expect(turn.settled).toBe(true);
    expect(turn.running).toBe(false);
    expect(workedForLabel(68_000, turn.running)).toBe("Worked for 1m 8s");
  });
});

describe("workedForLabel", () => {
  it("formats completed and live durations", () => {
    expect(workedForLabel(65_000, false)).toBe("Worked for 1m 5s");
    expect(workedForLabel(65_000, true)).toBe("Working for 1m 5s");
    expect(workedForLabel(undefined, true)).toBe("Working…");
    expect(workedForLabel(undefined, false)).toBe("Worked");
  });

  it("live label counts whole seconds; settled keeps exact tenths", () => {
    // The header ticks once a second, so 9.5s → 10.5s would look fake.
    expect(workedForLabel(400, true)).toBe("Working for 0s");
    expect(workedForLabel(9_500, true)).toBe("Working for 9s");
    expect(workedForLabel(9_999, true)).toBe("Working for 9s");
    expect(workedForLabel(10_000, true)).toBe("Working for 10s");
    expect(workedForLabel(9_500, false)).toBe("Worked for 9.5s");
  });

  it("displayed seconds track elapsed time from the turn anchor", () => {
    vi.useFakeTimers();
    try {
      const startedAt = 1_700_000_000_000;
      vi.setSystemTime(startedAt);
      const labelAt = () => workedForLabel(Date.now() - startedAt, true);
      expect(labelAt()).toBe("Working for 0s");
      vi.advanceTimersByTime(1_000);
      expect(labelAt()).toBe("Working for 1s");
      vi.advanceTimersByTime(64_000);
      expect(labelAt()).toBe("Working for 1m 5s");
      // Settled: duration comes from the recorded completion, so the
      // label is frozen no matter how far the clock moves afterwards.
      const settled = workedForLabel(65_400, false);
      vi.advanceTimersByTime(600_000);
      expect(workedForLabel(65_400, false)).toBe(settled);
      expect(settled).toBe("Worked for 1m 5s");
    } finally {
      vi.useRealTimers();
    }
  });

  it("matches a real measured wait", async () => {
    const startedAt = Date.now();
    await new Promise((resolve) => setTimeout(resolve, 1_100));
    const elapsedMs = Date.now() - startedAt;
    expect(elapsedMs).toBeGreaterThanOrEqual(1_100);
    expect(elapsedMs).toBeLessThan(2_000);
    expect(workedForLabel(elapsedMs, true)).toBe("Working for 1s");
  });

  it("anchor and elapsed come from user input to terminal completion", () => {
    const messages: MessageInfo[] = [
      { id: "u1", type: "user", text: "go", time: { created: 10_000 } },
      assistant("a1", [{ type: "text", text: "Done." }], 75_400),
    ];
    // assistant() stamps created=1_000; the turn clock must still start
    // at the user input (10_000), not the first step.
    const { byMessageId } = deriveTurnMetrics(messages);
    const metrics = byMessageId.get("a1")!;
    expect(metrics.startedAt).toBe(10_000);
    expect(metrics.elapsedMs).toBe(65_400);
    expect(workedForLabel(metrics.elapsedMs, false)).toBe("Worked for 1m 5s");
    const live = deriveTurnMetrics(messages.slice(0, 1), { busy: true }).live;
    expect(live?.startedAt).toBe(10_000);
  });
});

describe("turnActivityLabel", () => {
  it("names the active tool, else streaming writing/thinking", () => {
    const toolBlocks = planTurnBlocks([
      assistant("a1", [
        { type: "text", text: "Checking." },
        {
          type: "tool",
          id: "t1",
          name: "websearch",
          state: { status: "running", input: { query: "rally" } },
        } as never,
      ]),
    ]);
    expect(turnActivityLabel(toolBlocks)).toBe("Searching the web");

    const writing = planTurnBlocks([assistant("a1", [{ type: "text", text: "Partial" }])]);
    expect(turnActivityLabel(writing)).toBe("Writing…");

    const thinking = planTurnBlocks([assistant("a1", [])]);
    expect(turnActivityLabel(thinking)).toBe("Thinking…");

    const done = planTurnBlocks([assistant("a1", [{ type: "text", text: "Done." }], 2_000)]);
    expect(turnActivityLabel(done)).toBeUndefined();
  });

  it("latest part wins over an earlier still-active part", () => {
    // Streaming narration after a running tool: writing, not the tool.
    const writingAfterTool = planTurnBlocks([
      assistant("a1", [
        {
          type: "tool",
          id: "t1",
          name: "websearch",
          state: { status: "running", input: { query: "rally" } },
        } as never,
      ]),
      assistant("a2", [{ type: "text", text: "Found it —" }]),
    ]);
    expect(turnActivityLabel(writingAfterTool)).toBe("Writing…");

    // A finished tool after streaming reasoning: no stale "Thinking…"
    // or tool claim from earlier parts.
    const finishedTool = planTurnBlocks([
      assistant("a1", [{ type: "reasoning", text: "hmm" } as never]),
      assistant("a2", [
        {
          type: "tool",
          id: "t1",
          name: "read",
          state: { status: "completed", input: { filePath: "a.ts" }, content: [] },
        } as never,
      ]),
    ]);
    expect(turnActivityLabel(finishedTool)).toBeUndefined();
  });
});

describe("rawToolPayload", () => {
  it("carries input, output, metadata and status for the raw modal", () => {
    const tool = normalizeToolPart({
      type: "tool",
      id: "t1",
      name: "shell",
      state: {
        status: "completed",
        input: { command: "ls" },
        content: [{ type: "text", text: "a.ts" }],
        metadata: { exit: 0 },
      },
    });
    expect(tool).not.toBeNull();
    const payload = rawToolPayload(tool!);
    expect(payload.tool).toBe("shell");
    expect(payload.status).toBe("completed");
    expect(payload.input).toEqual({ command: "ls" });
    expect(payload.output).toBe("a.ts");
    expect(payload.metadata).toEqual({ exit: 0 });
  });
});

describe("storedFileHref", () => {
  it("only returns loadable hrefs, never a bare workspace path", () => {
    expect(storedFileHref({ uri: "https://example.com/a.pdf", name: "a.pdf" })).toBe(
      "https://example.com/a.pdf",
    );
    expect(storedFileHref({ data: "aGk=", mime: "text/plain", name: "a.txt" })).toBe(
      "data:text/plain;base64,aGk=",
    );
    expect(storedFileHref({ uri: "src/main.ts", name: "main.ts" })).toBeNull();
    expect(storedFileHref({ name: "main.ts" })).toBeNull();
  });
});

describe("resolveTurnRunning (one working indicator, sidebar agreement)", () => {
  // Exact reported sequence: narration + tool, then an intermediate
  // text step ending in tool-calls at 51.2s. The chat showed a settled
  // "Worked for 51.2s" while the sidebar still showed the session
  // running; earlier the same turn showed two Working lines (header +
  // end of transcript) with timers 1s apart.
  const intermediate: MessageInfo[] = [
    { id: "u1", type: "user", text: "go", time: { created: 0 } },
    {
      id: "a1",
      type: "assistant",
      finish: "tool-calls",
      time: { created: 1_000, completed: 20_000 },
      content: [
        { type: "text", text: "Checking the files first." },
        {
          type: "tool",
          id: "t1",
          name: "read",
          state: { status: "completed", input: { filePath: "a.ts" }, content: [] },
        } as never,
      ],
    },
    {
      id: "a2",
      type: "assistant",
      finish: "tool-calls",
      time: { created: 20_000, completed: 51_200 },
      content: [{ type: "text", text: "Found it — now checking the rest." }],
    },
  ];

  it("intermediate tool-calls narration never settles the turn", () => {
    const turn = segmentTurnBlocks(planTurnBlocks(intermediate))[1]!;
    if (turn.kind !== "turn") throw new Error("expected a turn");
    expect(turn.settled).toBe(false);
    expect(turn.running).toBe(true);
    // Busy (sidebar isTurnRunning) or even a lagging busy flag: live.
    expect(resolveTurnRunning(turn, true)).toBe(true);
    expect(resolveTurnRunning(turn, false)).toBe(true);
    expect(workedForLabel(51_200, resolveTurnRunning(turn, true))).toBe(
      "Working for 51s",
    );
  });

  it("busy wins over a structural settle; real completion settles once", () => {
    const done: MessageInfo[] = [
      ...intermediate,
      {
        id: "a3",
        type: "assistant",
        finish: "stop",
        time: { created: 51_200, completed: 60_000 },
        content: [{ type: "text", text: "All done." }],
      },
    ];
    const turn = segmentTurnBlocks(planTurnBlocks(done))[1]!;
    if (turn.kind !== "turn") throw new Error("expected a turn");
    expect(turn.settled).toBe(true);
    // Session still busy (tool/subagent finishing after the text step):
    // chat stays Working, agreeing with the sidebar and Stop button.
    expect(resolveTurnRunning(turn, true)).toBe(true);
    // Busy clears on real completion/error/interrupt: settled, frozen.
    expect(resolveTurnRunning(turn, false)).toBe(false);
    expect(workedForLabel(60_000, resolveTurnRunning(turn, false))).toBe(
      "Worked for 1m 0s",
    );
  });

  it("idle, settled and absent turns show no indicator", () => {
    expect(resolveTurnRunning(undefined, false)).toBe(false);
    expect(resolveTurnRunning({ running: false, settled: true }, false)).toBe(false);
    // Stale intrinsic activity in a settled turn stays settled.
    expect(resolveTurnRunning({ running: true, settled: true }, false)).toBe(false);
    // Just sent, no assistant segment yet: busy alone shows it.
    expect(resolveTurnRunning(undefined, true)).toBe(true);
  });

  it("exactly one WorkingIndicator render site in chat.tsx", () => {
    const source = readFileSync(new URL("./chat.tsx", import.meta.url), "utf8");
    expect(source.match(/<WorkingIndicator[\s>]/g)).toHaveLength(1);
    // The pulsing dot lives only inside that one indicator.
    expect(source.match(/<WorkingDot \/>/g)).toHaveLength(1);
  });
});
