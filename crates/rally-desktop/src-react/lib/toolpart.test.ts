import { describe, expect, it } from "vitest";

import {
  applyLiveFragmentEvent,
  childEventUpdate,
  deriveChildStatus,
  diffTotals,
  exitInfo,
  formatDuration,
  humanizeToolName,
  isImageViewTool,
  isBackgroundAck,
  inputRows,
  mergeLiveFragments,
  nestedInputSummary,
  nestedToolCalls,
  normalizeToolPart,
  parseSyntheticImage,
  parseSyntheticShell,
  parseSyntheticSubagent,
  planAssistantParts,
  planTranscriptRows,
  planTurnBlocks,
  pruneLiveFragments,
  questionAnswers,
  statusLabel,
  stripSubagentTags,
  summarizeToolGroup,
  subagentSpawn,
  toolDurationMs,
  toolIcon,
  toolOutputFiles,
  toolOutputText,
  toolSummary,
  toolTodos,
  viewedImageFiles,
  withProgressMetadata,
  type NormalizedTool,
} from "./toolpart";

function tool(part: Record<string, unknown>): NormalizedTool {
  const normalized = normalizeToolPart({ type: "tool", id: "call-1", ...part });
  if (!normalized) throw new Error("expected a tool part");
  return normalized;
}

describe("normalizeToolPart", () => {
  it("returns null for non-tool parts", () => {
    expect(normalizeToolPart({ type: "text", text: "hi" })).toBeNull();
    expect(normalizeToolPart(null)).toBeNull();
    expect(normalizeToolPart("tool")).toBeNull();
  });

  it("keeps streaming input as the raw string and still summarizes it", () => {
    const streaming = tool({
      name: "shell",
      state: { status: "streaming", input: '{"command": "npm te' },
      time: { created: 1_000 },
    });
    expect(streaming.status).toBe("streaming");
    expect(streaming.input).toBeNull();
    expect(streaming.inputRaw).toBe('{"command": "npm te');
    expect(toolSummary(streaming)).toBe("npm te");
    expect(statusLabel(streaming)).toBe("Preparing");
  });

  it("parses a completed streaming string once it is whole JSON", () => {
    const streaming = tool({
      name: "read",
      state: { status: "streaming", input: '{"filePath": "/tmp/a.ts"}' },
    });
    expect(toolSummary(streaming)).toBe("/tmp/a.ts");
  });

  it("normalizes running with empty metadata", () => {
    const running = tool({
      name: "grep",
      state: { status: "running", input: { pattern: "foo", path: "src" }, metadata: {} },
      time: { created: 100, ran: 200 },
    });
    expect(running.status).toBe("running");
    expect(running.metadata).toEqual({});
    expect(toolDurationMs(running, 1_200)).toBe(1_000);
  });

  it("normalizes completed content, files and metadata", () => {
    const done = tool({
      name: "webfetch",
      state: {
        status: "completed",
        input: { url: "https://example.com" },
        content: [
          { type: "text", text: "page body" },
          { type: "file", uri: "https://example.com/a.png", mime: "image/png", name: "a.png" },
        ],
        metadata: { provider: "x" },
      },
      time: { created: 0, ran: 100, completed: 2_600 },
    });
    expect(toolOutputText(done)).toBe("page body");
    expect(toolOutputFiles(done)).toHaveLength(1);
    expect(toolOutputFiles(done)[0]?.mime).toBe("image/png");
    expect(toolDurationMs(done)).toBe(2_500);
    expect(statusLabel(done)).toBe("Completed");
  });

  it("surfaces the error message and type", () => {
    const failed = tool({
      name: "read",
      state: {
        status: "error",
        input: { filePath: "/nope" },
        error: { type: "not_found", message: "File not found: /nope", status: 404 },
      },
    });
    expect(failed.status).toBe("error");
    expect(failed.error).toEqual({
      type: "not_found",
      message: "File not found: /nope",
      status: 404,
    });
    expect(statusLabel(failed)).toBe("Failed");
  });

  it("treats an unrecognised status as neutral unknown, never success", () => {
    const weird = tool({ name: "shell", state: { status: "pending", input: {} } });
    expect(weird.status).toBe("unknown");
    expect(statusLabel(weird)).toBe("Unknown status (pending)");
    const missing = tool({ name: "shell", state: { input: {} } });
    expect(missing.status).toBe("unknown");
    expect(statusLabel(missing)).toBe("Unknown status");
  });

  it("merges SSE progress metadata only while active", () => {
    const running = tool({
      name: "shell",
      state: { status: "running", input: { command: "ls" }, metadata: {} },
    });
    expect(withProgressMetadata(running, { pid: 42 }).metadata).toEqual({ pid: 42 });
    const done = tool({
      name: "shell",
      state: { status: "completed", input: {}, content: [{ type: "text", text: "ok" }] },
    });
    expect(withProgressMetadata(done, { pid: 42 }).metadata).toEqual({});
  });
});

describe("labels and icons", () => {
  it("humanizes known, team and MCP-namespaced names", () => {
    expect(humanizeToolName("websearch")).toBe("Searched web");
    expect(humanizeToolName("todowrite")).toBe("Todo list");
    expect(humanizeToolName("team_claim_task")).toBe("Team claim task");
    expect(humanizeToolName("mcp__github__create_issue")).toBe("Github · Create issue");
    expect(humanizeToolName("mcp__linear__list_issues")).toBe("Linear · List issues");
    expect(humanizeToolName("some_custom_tool")).toBe("Some custom tool");
  });

  it("maps icons for the full tool set", () => {
    expect(toolIcon("shell")).toBe("terminal");
    expect(toolIcon("todowrite")).toBe("check");
    expect(toolIcon("execute")).toBe("command");
    expect(toolIcon("skill")).toBe("spark");
    expect(toolIcon("list")).toBe("folder");
    expect(toolIcon("team_status")).toBe("users");
    expect(toolIcon("mcp__github__create_issue")).toBe("plug");
    expect(toolIcon("mcp__x__grep")).toBe("search");
    expect(toolIcon("question")).toBe("info");
  });
});

describe("toolSummary per-tool priority", () => {
  it("grep shows the pattern before the searched path", () => {
    const grep = tool({
      name: "grep",
      state: { status: "completed", input: { path: "src", pattern: "TODO" }, content: [] },
    });
    expect(toolSummary(grep)).toBe("TODO  in src");
  });

  it("shell, glob, webfetch, websearch, skill summaries", () => {
    const make = (name: string, input: Record<string, unknown>) =>
      tool({ name, state: { status: "completed", input, content: [] } });
    expect(toolSummary(make("shell", { command: "ls -la", description: "list" }))).toBe("ls -la");
    expect(toolSummary(make("glob", { pattern: "**/*.ts", path: "src" }))).toBe("**/*.ts  in src");
    expect(toolSummary(make("webfetch", { url: "https://x.dev" }))).toBe("https://x.dev");
    expect(toolSummary(make("websearch", { query: "rally gui" }))).toBe("rally gui");
    expect(toolSummary(make("skill", { id: "documents" }))).toBe("documents");
    expect(toolSummary(make("edit", { filePath: "a.ts" }))).toBe("a.ts");
    expect(toolSummary(make("team_claim", { description: "claim the task" }))).toBe(
      "claim the task",
    );
  });

  it("todowrite summarizes progress and exposes the checklist", () => {
    const todo = tool({
      name: "todowrite",
      state: {
        status: "completed",
        input: {
          todos: [
            { content: "one", status: "completed" },
            { content: "two", status: "in_progress", priority: "high" },
          ],
        },
        content: [{ type: "text", text: "ok" }],
        metadata: {
          todos: [
            { content: "one", status: "completed" },
            { content: "two", status: "in_progress", priority: "high" },
          ],
        },
      },
    });
    expect(toolSummary(todo)).toBe("1/2 done");
    expect(toolTodos(todo)).toHaveLength(2);
    expect(toolTodos(todo)[1]).toEqual({ content: "two", status: "in_progress", priority: "high" });
  });

  it("question shows header and pairs answers", () => {
    const question = tool({
      name: "question",
      state: {
        status: "completed",
        input: { questions: [{ header: "Approach", question: "Which one?" }] },
        content: [{ type: "text", text: "A" }],
        metadata: { answers: [["Option A"]] },
      },
    });
    expect(toolSummary(question)).toBe("Approach");
    expect(questionAnswers(question)).toEqual([
      { header: "Approach", question: "Which one?", answers: ["Option A"] },
    ]);
  });
});

describe("execute nested calls", () => {
  it("lists nested toolCalls with honest statuses", () => {
    const execute = tool({
      name: "execute",
      state: {
        status: "completed",
        input: { code: "await tools.read(...)" },
        content: [{ type: "text", text: "done" }],
        metadata: {
          toolCalls: [
            { tool: "read", status: "completed", input: { filePath: "a.ts" } },
            { tool: "grep", status: "error" },
            { tool: "mystery", status: "weird" },
          ],
        },
      },
    });
    const calls = nestedToolCalls(execute);
    expect(calls.map((c) => c.status)).toEqual(["completed", "error", "unknown"]);
    expect(calls[0]?.label).toBe("Read file");
    expect(toolSummary(execute)).toBe("3 nested calls");
  });

  it("never leaks raw code or IDs into the activity label", () => {
    const execute = tool({
      name: "execute",
      state: {
        status: "completed",
        input: { code: "const tabID = await tools.browser.tabs.open({url:'https://www.youtube.com/'})" },
        content: [{ type: "text", text: "done" }],
        metadata: {},
      },
    });
    expect(toolSummary(execute)).toBe("browser code");
    expect(nestedInputSummary({ tabID: "abc", url: "https://www.youtube.com/" })).toBe(
      "https://www.youtube.com/",
    );
    expect(nestedInputSummary({ tabID: "abc" })).toBe("");
    expect(nestedInputSummary("const tabID = 1;")).toBe("");
  });
});

describe("exit info and diffs", () => {
  it("reports exit codes, timeout and truncation", () => {
    const ok = tool({
      name: "shell",
      state: { status: "completed", input: {}, content: [], metadata: { exit: 0 } },
    });
    expect(exitInfo(ok)).toMatchObject({ label: "exit 0", ok: true });
    const bad = tool({
      name: "shell",
      state: {
        status: "completed",
        input: {},
        content: [],
        metadata: { exit: 1, truncated: true },
      },
    });
    expect(exitInfo(bad)).toMatchObject({ label: "exit 1", ok: false, truncated: true });
    const timedOut = tool({
      name: "shell",
      state: { status: "error", input: {}, error: { message: "x" }, metadata: { timeout: true } },
    });
    expect(exitInfo(timedOut)?.label).toBe("timeout");
    expect(exitInfo(tool({ name: "read", state: { status: "completed", input: {}, content: [] } }))).toBeNull();
  });

  it("totals diff additions/deletions from metadata.files", () => {
    const edit = tool({
      name: "edit",
      state: {
        status: "completed",
        input: { filePath: "a.ts" },
        content: [{ type: "text", text: "ok" }],
        metadata: {
          files: [
            { file: "a.ts", patch: "@@", status: "modified", additions: 3, deletions: 1 },
            { file: "b.ts", patch: "@@", status: "added", additions: 10, deletions: 0 },
          ],
        },
      },
    });
    expect(diffTotals(edit)).toEqual({ additions: 13, deletions: 1 });
  });
});

describe("duration formatting", () => {
  it("formats ms, seconds, minutes", () => {
    expect(formatDuration(320)).toBe("320ms");
    expect(formatDuration(3_200)).toBe("3.2s");
    expect(formatDuration(45_000)).toBe("45s");
    expect(formatDuration(125_000)).toBe("2m 5s");
    expect(formatDuration(3_660_000)).toBe("1h 1m");
  });
});

describe("inputRows", () => {
  it("renders readable rows, multiline for long/nested values", () => {
    const shell = tool({
      name: "shell",
      state: {
        status: "completed",
        input: { command: "echo hi", timeout: 30, env: { A: "1" } },
        content: [],
      },
    });
    const rows = inputRows(shell);
    expect(rows[0]).toEqual({ key: "command", value: "echo hi", multiline: false });
    expect(rows[1]).toEqual({ key: "timeout", value: "30", multiline: false });
    expect(rows[2]?.multiline).toBe(true);
  });
});

describe("subagent spawn detection", () => {
  it("a completed spawn part means spawned, with the child id", () => {
    const spawn = tool({
      name: "subagent",
      state: {
        status: "completed",
        input: { name: "scout", description: "look around", prompt: "go" },
        content: [{ type: "text", text: "started" }],
        metadata: { sessionID: "ses_child", status: "running" },
      },
    });
    expect(subagentSpawn(spawn)).toEqual({ childID: "ses_child", spawned: true });
  });

  it("no child id yet while the spawn call itself is running", () => {
    const pending = tool({
      name: "subagent",
      state: { status: "running", input: { description: "x" }, metadata: {} },
    });
    expect(subagentSpawn(pending)).toBeNull();
    const other = tool({
      name: "shell",
      state: { status: "completed", input: {}, content: [], metadata: { sessionID: "ses_x" } },
    });
    expect(subagentSpawn(other)).toBeNull();
  });
});

describe("synthetic subagent results", () => {
  const message = {
    id: "msg-1",
    type: "synthetic",
    text: '<subagent id="ses_child" state="completed">All done.\nDetails here.</subagent>',
    metadata: { source: "subagent", childID: "ses_child", agent: "scout", state: "completed" },
  };

  it("parses metadata and strips the wrapper tags", () => {
    expect(parseSyntheticSubagent(message)).toEqual({
      childID: "ses_child",
      agent: "scout",
      state: "completed",
      rawState: "completed",
      body: "All done.\nDetails here.",
    });
    expect(stripSubagentTags("plain")).toBe("plain");
  });

  it("ignores non-synthetic and unrelated synthetic messages", () => {
    expect(parseSyntheticSubagent({ type: "assistant", text: "hi" })).toBeNull();
    expect(
      parseSyntheticSubagent({ type: "synthetic", text: "note", metadata: { source: "system" } }),
    ).toBeNull();
  });

  it("groups consecutive follow-ups per child and drops exact duplicates", () => {
    const followUp = {
      ...message,
      id: "msg-2",
      text: "<subagent>Second result.</subagent>",
    };
    const duplicate = { ...followUp, id: "msg-3" };
    const other = { id: "msg-4", type: "user", text: "thanks" };
    const rows = planTranscriptRows([message, followUp, duplicate, other]);
    expect(rows).toHaveLength(2);
    const group = rows[0];
    expect(group?.kind).toBe("synthetic-group");
    if (group?.kind === "synthetic-group") {
      expect(group.results).toHaveLength(2);
      expect(group.childID).toBe("ses_child");
    }
    expect(rows[1]?.kind).toBe("message");
  });

  it("does not group results separated by other messages", () => {
    const rows = planTranscriptRows([
      message,
      { id: "u", type: "user", text: "go on" },
      { ...message, id: "msg-9" },
    ]);
    expect(rows.map((r) => r.kind)).toEqual(["synthetic-group", "message", "synthetic-group"]);
  });
});

describe("synthetic image results", () => {
  it("parses a completed notice and prefers the exact saved path from the body", () => {
    const result = parseSyntheticImage({
      id: "msg-img-1",
      type: "synthetic",
      text:
        '<image id="image_1" state="completed">\n' +
        "Image request finished. Saved image: /home/user/pics/hero.png (openai/gpt-image-2).\n" +
        "Use the read tool on this path to view the image.\n</image>",
      // Metadata path is the requested stem, without the real extension.
      metadata: {
        source: "experimental_image_generate",
        jobID: "image_1",
        state: "completed",
        path: "/home/user/pics/hero",
      },
    });
    expect(result?.state).toBe("completed");
    expect(result?.path).toBe("/home/user/pics/hero.png");
    expect(result?.model).toBe("openai/gpt-image-2");
    expect(result?.body).toContain("Saved image: /home/user/pics/hero.png");
    expect(result?.body).not.toContain("<image");
  });

  it("keeps the failure reason verbatim instead of swallowing it", () => {
    const result = parseSyntheticImage({
      id: "msg-img-2",
      type: "synthetic",
      text:
        '<image id="image_2" state="error">\n' +
        "Image request failed for /home/user/pics/hero: ChatGPT token sharing " +
        "doesn't support this API route.\n</image>",
      metadata: {
        source: "experimental_image_generate",
        jobID: "image_2",
        state: "error",
        path: "/home/user/pics/hero",
      },
    });
    expect(result?.state).toBe("error");
    expect(result?.body).toContain("token sharing doesn't support this API route");
    expect(result?.path).toBe("/home/user/pics/hero");
  });

  it("falls back to the wrapper tag and never invents a state or body", () => {
    const tagged = parseSyntheticImage({
      type: "synthetic",
      text: '<image id="image_3" state="cancelled">Image request was cancelled.</image>',
    });
    expect(tagged?.state).toBe("cancelled");
    const bare = parseSyntheticImage({
      type: "synthetic",
      text: "",
      metadata: { source: "experimental_image_generate", state: "error" },
    });
    expect(bare?.body).toContain("no error text was recorded");
    expect(
      parseSyntheticImage({ type: "synthetic", text: "note", metadata: { source: "system" } }),
    ).toBeNull();
    expect(parseSyntheticImage({ type: "assistant", text: "<image>hi</image>" })).toBeNull();
  });

  it("labels the image tool and summarizes it by prompt", () => {
    const call = tool({
      name: "experimental_image_generate",
      state: {
        status: "completed",
        input: { prompt: "a red cap on a cat", path: "pics/cat.png" },
        content: [{ type: "text", text: "Image job image_1 started in the background." }],
        metadata: { path: "pics/cat", model: "openai/gpt-image-2", jobID: "image_1" },
      },
    });
    expect(call.label).toBe("Generate image");
    expect(call.icon).toBe("image");
    expect(toolSummary(call)).toBe("a red cap on a cat");
  });
});

describe("synthetic shell results", () => {
  // Fixture from ahmed's screenshot: AppImage launch, 120s timeout, exit 143.
  const message = {
    id: "msg-shell-1",
    type: "synthetic",
    text:
      '<shell id="sh_2cbd419af001bmaWAn4gJwXmg7" state="completed" ' +
      'command="/home/souaib/.local/opt/rally-desktop/rally-desktop-0.4.0.AppImage">\n' +
      "rally desktop: using server at http://<redacted>@127.0.0.1:18107\n" +
      "Command timed out after 120 seconds. If it needs longer and isn't waiting for input, rerun with a larger timeout.\n\n" +
      "Exit code: 143 (SIGTERM)\n</shell>",
    metadata: { source: "shell", shellID: "sh_2cbd419af001bmaWAn4gJwXmg7", state: "completed" },
  };

  it("strips the wrapper and reads command, timeout and exit from the body", () => {
    const result = parseSyntheticShell(message);
    expect(result?.command).toBe(
      "/home/souaib/.local/opt/rally-desktop/rally-desktop-0.4.0.AppImage",
    );
    expect(result?.body).not.toContain("<shell");
    expect(result?.body).not.toContain("</shell>");
    expect(result?.body).toContain("<redacted>@127.0.0.1:18107");
    expect(result?.timedOut).toBe(true);
    expect(result?.timeoutSeconds).toBe(120);
    expect(result?.exit).toBe(143);
    expect(result?.signal).toBe("SIGTERM");
    expect(result?.byUser).toBe(false);
  });

  it("prefers metadata exit/signal/timeout and handles quoted commands", () => {
    const result = parseSyntheticShell({
      type: "synthetic",
      text: '<shell id="sh_1" state="completed" command="echo "hi there"">\nhi there\n</shell>',
      metadata: {
        source: "shell",
        state: "completed",
        exit: 0,
        truncated: true,
      },
    });
    expect(result?.command).toBe('echo "hi there"');
    expect(result?.exit).toBe(0);
    expect(result?.timedOut).toBe(false);
    expect(result?.truncated).toBe(true);
  });

  it("marks user-run commands and ignores unrelated messages", () => {
    const byUser = parseSyntheticShell({
      type: "synthetic",
      text: 'The following shell command was executed by the user:\n<shell id="sh_2" state="cancelled" command="sleep 100">\nCancelled\n</shell>',
      metadata: { source: "shell", state: "cancelled", killed: true },
    });
    expect(byUser?.byUser).toBe(true);
    expect(byUser?.state).toBe("cancelled");
    expect(byUser?.killed).toBe(true);
    expect(parseSyntheticShell({ type: "assistant", text: "<shell>hi</shell>" })).toBeNull();
  });

  it("keeps redirects and literal closing tags in the body intact", () => {
    const redirect = parseSyntheticShell({
      type: "synthetic",
      text: '<shell id="sh_3" state="completed" command="echo hi > out.txt">\ndone\n</shell>',
      metadata: { source: "shell", state: "completed", exit: 0 },
    });
    expect(redirect?.command).toBe("echo hi > out.txt");
    expect(redirect?.body).toBe("done");
    const literal = parseSyntheticShell({
      type: "synthetic",
      text: '<shell id="sh_4" state="completed" command="cat x">\n</shell> inside\n</shell>',
      metadata: { source: "shell", state: "completed", exit: 0 },
    });
    expect(literal?.body).toBe("</shell> inside");
  });

  it("reads boolean timeout metadata and anchors body notices to the tail", () => {
    const timedOut = parseSyntheticShell({
      type: "synthetic",
      text:
        '<shell id="sh_5" state="completed" command="sleep 999">\n' +
        "Command timed out. If it needs longer and isn't waiting for input, rerun with a larger timeout.\n" +
        "Exit code: unknown\n</shell>",
      metadata: { source: "shell", state: "completed", timeout: true },
    });
    expect(timedOut?.timedOut).toBe(true);
    expect(timedOut?.timeoutSeconds).toBeUndefined();
    // Output echoing "Exit code: 1" mid-body is not a failure notice.
    const echo = parseSyntheticShell({
      type: "synthetic",
      text: '<shell id="sh_6" state="completed" command="run-tests">\nExit code: 1\nall good\n</shell>',
      metadata: { source: "shell", state: "completed" },
    });
    expect(echo?.exit).toBeUndefined();
    expect(echo?.timedOut).toBe(false);
    // Same for an echoed timeout sentence that is not the tail notice.
    const echoTimeout = parseSyntheticShell({
      type: "synthetic",
      text:
        '<shell id="sh_7" state="completed" command="grep log">\n' +
        "Command timed out after 5 seconds. If it needs longer and isn't waiting for input, rerun with a larger timeout.\n" +
        "found in log, command itself finished fine\n</shell>",
      metadata: { source: "shell", state: "completed", exit: 0 },
    });
    expect(echoTimeout?.timedOut).toBe(false);
    expect(
      parseSyntheticShell({ type: "synthetic", text: "note", metadata: { source: "system" } }),
    ).toBeNull();
  });
});

describe("deriveChildStatus", () => {
  it("live signals win over historical results", () => {
    expect(deriveChildStatus({ syntheticState: "completed", active: true })).toBe("working");
    expect(deriveChildStatus({ syntheticState: "completed", waitingApproval: true })).toBe(
      "waiting",
    );
    expect(deriveChildStatus({ liveTerminal: "failed", syntheticState: "completed" })).toBe(
      "failed",
    );
  });

  it("falls back to synthetic state, then outcome, then honest unknown", () => {
    expect(deriveChildStatus({ syntheticState: "error", active: false })).toBe("failed");
    expect(deriveChildStatus({ syntheticState: "cancelled" })).toBe("cancelled");
    expect(deriveChildStatus({ outcome: "completed", active: false })).toBe("done");
    expect(deriveChildStatus({})).toBe("unknown");
    expect(deriveChildStatus({ active: false })).toBe("unknown");
  });
});

describe("childEventUpdate", () => {
  it("maps tool, text, execution and permission events", () => {
    expect(childEventUpdate("session.tool.called", { name: "grep" })?.activity).toBe(
      "Running Searched files",
    );
    expect(childEventUpdate("session.text.delta", { delta: "hello" })?.snippet).toBe("hello");
    // Real wire names are `session.execution.*`; bare spellings are legacy.
    expect(childEventUpdate("session.execution.succeeded", {})).toMatchObject({
      liveTerminal: "done",
      refetch: true,
    });
    expect(childEventUpdate("session.execution.started", {})?.liveWorking).toBe(true);
    expect(childEventUpdate("execution.succeeded", {})).toMatchObject({
      liveTerminal: "done",
      refetch: true,
    });
    expect(childEventUpdate("execution.interrupted", {})?.liveTerminal).toBe("cancelled");
    expect(childEventUpdate("permission.asked", {})?.waitingApproval).toBe(true);
    expect(childEventUpdate("session.created", {})).toBeNull();
  });
});

describe("live text overlay ordering", () => {
  const rest: Array<{id:string;type:string;content:Array<{type:string;text?:string;id?:string;name?:string}>}> = [
    {
      id: "msg1",
      type: "assistant",
      content: [
        { type: "text", text: "" },
        { type: "tool", id: "c1", name: "shell" },
        { type: "text", text: "" },
        { type: "tool", id: "c2", name: "read" },
      ],
    },
  ];
  const order = (messages: typeof rest) =>
    messages[0]!.content.map((p) => (p.type === "text" ? `text:${p.text}` : `tool:${p.id}`));

  it("shows narration before tools while tools still run, then next narration", () => {
    let overlay = applyLiveFragmentEvent(new Map(), "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 0,
      partOrdinal: 0,
      delta: "Checking…",
    });
    expect(order(mergeLiveFragments(rest, overlay))).toEqual([
      "text:Checking…",
      "tool:c1",
      "text:",
      "tool:c2",
    ]);
    overlay = applyLiveFragmentEvent(overlay, "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 1,
      partOrdinal: 2,
      delta: "Done.",
    });
    expect(order(mergeLiveFragments(rest, overlay))).toEqual([
      "text:Checking…",
      "tool:c1",
      "text:Done.",
      "tool:c2",
    ]);
  });

  it("inserts pre-tool narration at its slot when the placeholder has not landed", () => {
    // REST race: tool parts landed, text placeholders have not. Holding the
    // narration invisible here is the "tools before the agent message" bug.
    const toolsOnly = [
      {
        id: "msg1",
        type: "assistant",
        content: [
          { type: "tool", id: "c1", name: "grep" },
          { type: "tool", id: "c2", name: "shell" },
        ],
      },
    ];
    let overlay = applyLiveFragmentEvent(new Map(), "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 0,
      partOrdinal: 0,
      delta: "Checking the project first.",
    });
    overlay = applyLiveFragmentEvent(overlay, "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 1,
      partOrdinal: 3,
      delta: "The tools agree; here is the result.",
    });
    const merged = mergeLiveFragments(toolsOnly, overlay);
    expect(order(merged)).toEqual([
      "text:Checking the project first.",
      "tool:c1",
      "tool:c2",
      "text:The tools agree; here is the result.",
    ]);
    // T3-clean plan: narration → collapsed group → narration.
    const plan = planAssistantParts(
      merged[0]!.content.map((p) =>
        p.type === "tool"
          ? { ...p, state: { status: "completed", input: {}, content: [] } }
          : p,
      ),
    );
    expect(plan.map((entry) => entry.kind)).toEqual(["part", "tool-group", "part"]);
    // When placeholders land in their true slots, fragments merge into
    // them — no duplication.
    const landed = [
      {
        id: "msg1",
        type: "assistant",
        content: [
          { type: "text", text: "" },
          { type: "tool", id: "c1", name: "grep" },
          { type: "tool", id: "c2", name: "shell" },
          { type: "text", text: "" },
        ],
      },
    ];
    expect(order(mergeLiveFragments(landed, overlay))).toEqual([
      "text:Checking the project first.",
      "tool:c1",
      "tool:c2",
      "text:The tools agree; here is the result.",
    ]);
  });

  it("does not split a tool group for an empty started fragment", () => {
    const toolsOnly = [
      {
        id: "msg1",
        type: "assistant",
        content: [
          { type: "tool", id: "c1", name: "grep" },
          { type: "tool", id: "c2", name: "shell" },
        ],
      },
    ];
    let overlay = applyLiveFragmentEvent(new Map(), "session.text.started", {
      assistantMessageID: "msg1",
      ordinal: 0,
      partOrdinal: 1,
    });
    expect(order(mergeLiveFragments(toolsOnly, overlay))).toEqual(["tool:c1", "tool:c2"]);
    overlay = applyLiveFragmentEvent(overlay, "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 0,
      partOrdinal: 1,
      delta: "Between tools.",
    });
    expect(order(mergeLiveFragments(toolsOnly, overlay))).toEqual([
      "tool:c1",
      "text:Between tools.",
      "tool:c2",
    ]);
  });

  it("holds fragments without a partOrdinal, never appends after tools", () => {
    const toolsOnly = [
      { id: "msg1", type: "assistant", content: [{ type: "tool", id: "c1", name: "grep" }] },
    ];
    const overlay = applyLiveFragmentEvent(new Map(), "session.text.delta", {
      assistantMessageID: "msg1",
      ordinal: 0,
      delta: "legacy, no slot known",
    });
    expect(order(mergeLiveFragments(toolsOnly, overlay))).toEqual(["tool:c1"]);
  });

  it("holds fragments whose placeholder has not landed, never appends", () => {
    const overlay = applyLiveFragmentEvent(new Map(), "session.text.delta", {
      assistantMessageID: "missing",
      ordinal: 0,
      delta: "held",
    });
    expect(order(mergeLiveFragments(rest, overlay))).toEqual([
      "text:",
      "tool:c1",
      "text:",
      "tool:c2",
    ]);
  });

  it("prunes ended fragments once REST catches up, no duplication", () => {
    let overlay = applyLiveFragmentEvent(new Map(), "session.text.ended", {
      assistantMessageID: "msg1",
      ordinal: 0,
      text: "Checking…",
    });
    const caughtUp = [
      {
        ...rest[0]!,
        content: rest[0]!.content.map((p, i) => (i === 0 ? { ...p, text: "Checking…" } : p)),
      },
    ];
    overlay = pruneLiveFragments(caughtUp, overlay);
    expect(overlay.size).toBe(0);
    expect(order(mergeLiveFragments(caughtUp, overlay))[0]).toBe("text:Checking…");
  });

  it("merges reasoning independently and ignores unrelated events", () => {
    const overlay = applyLiveFragmentEvent(new Map(), "session.reasoning.delta", {
      assistantMessageID: "msg1",
      ordinal: 0,
      delta: "thinking",
    });
    expect(applyLiveFragmentEvent(overlay, "session.tool.called", {})).toBe(overlay);
    const withReasoning = [
      { id: "msg1", type: "assistant", content: [{ type: "reasoning", text: "" }, { type: "tool", id: "c1" }] },
    ];
    expect(mergeLiveFragments(withReasoning, overlay)[0]!.content[0]!.text).toBe("thinking");
  });
});

describe("collapsed tool groups", () => {
  const part = (id: string, name: string, status: string) => ({
    type: "tool",
    id,
    name,
    state: { status, input: {}, content: [] },
  });

  it("groups consecutive tools and keeps narration between groups", () => {
    const plan = planAssistantParts([
      { type: "text", text: "Checking…" },
      part("c1", "grep", "completed"),
      part("c2", "shell", "running"),
      { type: "text", text: "" },
      part("c3", "read", "error"),
      { type: "file" },
      part("c4", "read", "completed"),
    ]);
    expect(plan.map((entry) => entry.kind)).toEqual([
      "part",
      "tool-group",
      "part",
      "tool-group",
      "part",
      "tool-group",
    ]);
    const groups = plan.filter((entry) => entry.kind === "tool-group");
    expect(groups.map((group) => group.entries.map((entry) => entry.kind === "tool" ? entry.tool.id : "thought"))).toEqual([
      ["c1", "c2"],
      ["c3"],
      ["c4"],
    ]);
    expect(groups[0]?.key).toBe("c1");
  });

  it("summarizes count, distinct labels and mixed statuses honestly", () => {
    const tools = [
      tool({ name: "grep", state: { status: "completed", input: {}, content: [] } }),
      tool({ name: "shell", state: { status: "running", input: {}, metadata: {} } }),
      tool({ name: "grep", state: { status: "error", input: {}, error: { message: "x" } } }),
    ];
    expect(summarizeToolGroup(tools)).toMatchObject({
      count: 3,
      active: 1,
      completed: 1,
      failed: 1,
      status: "error",
      title: "1 command · 2 searches",
      labels: "Searched files · Ran command",
      statusText: "1 running · 1 failed · 1 completed",
    });
  });

  it("uses singular wording and completed status for one finished tool", () => {
    const done = tool({
      name: "read",
      state: { status: "completed", input: {}, content: [] },
    });
    expect(summarizeToolGroup([done])).toMatchObject({
      status: "completed",
      title: "1 read",
      labels: "Read file",
      statusText: "1 completed",
    });
  });
});

describe("thoughts in collapsed groups", () => {
  const part = (id: string, name: string, status: string) => ({
    type: "tool",
    id,
    name,
    state: { status, input: {}, content: [] },
  });

  it("groups consecutive thoughts with tools, summary counts each category", () => {
    const plan = planAssistantParts([
      { type: "reasoning", text: "plan" },
      part("c1", "shell", "completed"),
      part("c2", "shell", "completed"),
      part("c3", "edit", "completed"),
      { type: "reasoning", text: "check" },
      { type: "text", text: "Done." },
    ]);
    expect(plan.map((entry) => entry.kind)).toEqual(["tool-group", "part"]);
    const group = plan[0]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries.map((entry) => entry.kind)).toEqual([
      "thought", "tool", "tool", "tool", "thought",
    ]);
    const tools = group.entries.flatMap((entry) => entry.kind === "tool" ? [entry.tool] : []);
    expect(summarizeToolGroup(tools, 2).title).toBe("2 commands · 1 edit · 2 thoughts");
  });

  it("hidden reasoning is omitted, not counted, and tools group across it", () => {
    const plan = planAssistantParts(
      [
        part("c1", "grep", "completed"),
        { type: "reasoning", text: "secret plan" },
        part("c2", "read", "completed"),
      ],
      { includeReasoning: false },
    );
    expect(plan).toHaveLength(1);
    const group = plan[0]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries).toHaveLength(2);
  });

  it("thought before narration folds into the following tool group", () => {
    // Live shape: reasoning streams first, then narration, then tools,
    // then narration — no lone thought pill above the message.
    const plan = planAssistantParts([
      { type: "reasoning", text: "plan" },
      { type: "text", text: "Checking first." },
      part("c1", "grep", "completed"),
      part("c2", "shell", "running"),
      { type: "text", text: "Tests are running." },
    ]);
    expect(plan.map((entry) => entry.kind)).toEqual(["part", "tool-group", "part"]);
    const group = plan[1]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries.map((entry) => entry.kind)).toEqual(["thought", "tool", "tool"]);
    // Empty live narration placeholder folds the same way, so the group
    // does not split while the narration delta is still in flight.
    const live = planAssistantParts([
      { type: "reasoning", text: "plan" },
      { type: "text", text: "" },
      part("c1", "grep", "completed"),
    ]);
    expect(live.map((entry) => entry.kind)).toEqual(["part", "tool-group"]);
    // Thought trailing a tool group stays with that group.
    const trailing = planAssistantParts([
      part("c1", "grep", "completed"),
      { type: "reasoning", text: "check" },
      { type: "text", text: "Next." },
      part("c2", "shell", "running"),
    ]);
    expect(trailing.map((entry) => entry.kind)).toEqual(["tool-group", "part", "tool-group"]);
    const first = trailing[0]!;
    if (first.kind !== "tool-group") throw new Error("expected group");
    expect(first.entries.map((entry) => entry.kind)).toEqual(["tool", "thought"]);
  });

  it("ack or file after narration does not resurrect the lone thought pill", () => {
    const ack = {
      type: "tool", id: "ack1", name: "subagent",
      state: { status: "completed", input: {}, content: [], metadata: { sessionID: "ses_child", status: "running" } },
    };
    const withTool = planAssistantParts([
      { type: "reasoning", text: "plan" },
      { type: "text", text: "Dispatching a checker." },
      ack,
      part("c1", "grep", "completed"),
    ]);
    expect(withTool.map((entry) => entry.kind)).toEqual(["part", "part", "tool-group"]);
    const group = withTool[2]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries.map((entry) => entry.kind)).toEqual(["thought", "tool"]);
    // Ack-only: thought group moves after narration + ack, before answer.
    const ackOnly = planAssistantParts([
      { type: "reasoning", text: "plan" },
      { type: "text", text: "Dispatching a checker." },
      ack,
      { type: "text", text: "Waiting on it." },
    ]);
    expect(ackOnly.map((entry) => entry.kind)).toEqual(["part", "part", "tool-group", "part"]);
    const fileFirst = planAssistantParts([
      { type: "reasoning", text: "plan" },
      { type: "text", text: "Here is the frame." },
      { type: "file" },
      part("c1", "read", "completed"),
    ]);
    expect(fileFirst.map((entry) => entry.kind)).toEqual(["part", "part", "tool-group"]);
  });

  it("thought-only group has no fake tool status", () => {
    expect(summarizeToolGroup([], 1)).toMatchObject({
      title: "1 thought",
      statusText: "",
      thoughts: 1,
    });
  });
});

describe("review fixes: visible spawn cards, empty thoughts, preparing", () => {
  const part = (id: string, name: string, status: string, ack = false) => ({
    type: "tool",
    id,
    name,
    state: {
      status,
      input: {},
      content: [],
      metadata: ack ? { sessionID: "ses_child", status: "running" } : {},
    },
  });

  it("subagent and image parts stay visible, never summarized as completed", () => {
    const plan = planAssistantParts([
      part("c1", "grep", "completed"),
      part("c2", "subagent", "completed", true),
      part("c3", "experimental_image_generate", "completed"),
      part("c4", "read", "completed"),
    ]);
    expect(plan.map((entry) => entry.kind)).toEqual([
      "tool-group", "part", "part", "tool-group",
    ]);
  });

  it("empty reasoning is omitted and not counted", () => {
    const plan = planAssistantParts([
      part("c1", "grep", "completed"),
      { type: "reasoning", text: "  " },
      part("c2", "read", "completed"),
    ]);
    expect(plan).toHaveLength(1);
    const group = plan[0]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries).toHaveLength(2);
  });

  it("background shell ack stays visible, never counted completed", () => {
    const bg = part("c9", "shell", "completed", true);
    expect(isBackgroundAck(tool({ name: "shell", state: bg.state }))).toBe(true);
    const plan = planAssistantParts([part("c1", "grep", "completed"), bg]);
    expect(plan.map((entry) => entry.kind)).toEqual(["tool-group", "part"]);
  });

  it("streaming tools read as preparing, not running", () => {
    const streaming = tool({ name: "read", state: { status: "streaming", input: "{}" } });
    expect(summarizeToolGroup([streaming]).statusText).toBe("1 preparing");
  });
});

describe("planTurnBlocks: one summary per turn across step messages", () => {
  const toolPart = (id: string, name: string, status = "completed") => ({
    type: "tool",
    id,
    name,
    state: { status, input: {}, content: [], metadata: {} },
  });
  const step = (id: string, name: string, status = "completed") => ({
    id,
    type: "assistant",
    time: { created: 1, completed: 2 },
    content: [
      { type: "reasoning", text: `thinking about ${name}` },
      toolPart(`${id}-call`, name, status),
    ],
  });
  const user = (id: string, text: string) => ({ id, type: "user", text, content: [] });
  const answer = (id: string, text: string) => ({
    id,
    type: "assistant",
    time: { created: 3, completed: 4 },
    content: [{ type: "text", text }],
  });

  it("aggregates the owner-evidence turn into ONE collapsed summary", () => {
    // GUI v0.3.0 exploded this into 7 rows (1 command · 1 thought, …);
    // the TUI showed one summary for the same turn.
    const blocks = planTurnBlocks([
      user("u1", "can yu open please the browser"),
      step("s1", "shell"),
      step("s2", "read"),
      step("s3", "shell"),
      step("s4", "read"),
      step("s5", "shell"),
      step("s6", "shell"),
      step("s7", "read"),
      answer("a1", "Opened it for you."),
    ]);
    expect(blocks.map((block) => block.kind)).toEqual([
      "message",
      "tool-group",
      "assistant-part",
      "assistant-actions",
    ]);
    const group = blocks[1]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    expect(group.entries).toHaveLength(14);
    const summary = summarizeToolGroup(
      group.entries.flatMap((entry) => (entry.kind === "tool" ? [entry.tool] : [])),
      group.entries.filter((entry) => entry.kind === "thought").length,
    );
    expect(summary.title).toBe("4 commands · 3 reads · 7 thoughts");
    expect(summary.statusText).toBe("7 completed");
    // Entries keep chronological order across messages for expansion.
    expect(group.entries.map((entry) => entry.messageId)).toEqual([
      "s1", "s1", "s2", "s2", "s3", "s3", "s4", "s4",
      "s5", "s5", "s6", "s6", "s7", "s7",
    ]);
  });

  it("narration stays before its tools and breaks runs between narrations", () => {
    const blocks = planTurnBlocks([
      user("u1", "check the project"),
      {
        id: "s1",
        type: "assistant",
        time: { created: 1, completed: 2 },
        content: [
          { type: "reasoning", text: "plan" },
          { type: "text", text: "Checking the project first." },
          toolPart("c1", "shell"),
        ],
      },
      step("s2", "read"),
      {
        id: "s3",
        type: "assistant",
        time: { created: 3, completed: 4 },
        content: [
          { type: "text", text: "Now the config:" },
          toolPart("c3", "grep"),
        ],
      },
      answer("a1", "All good."),
    ]);
    expect(blocks.map((block) => block.kind)).toEqual([
      "message",
      "assistant-part", // narration first
      "tool-group", // s1 thought+shell merged with s2 thought+read
      "assistant-part", // second narration breaks the run
      "tool-group",
      "assistant-part",
      "assistant-actions",
    ]);
    const first = blocks[2]!;
    if (first.kind !== "tool-group") throw new Error("expected group");
    expect(first.entries).toHaveLength(4);
    const narration = blocks[1]!;
    if (narration.kind !== "assistant-part") throw new Error("expected part");
    expect((narration.part as { text?: string }).text).toBe("Checking the project first.");
  });

  it("user messages break aggregation; empty placeholders do not", () => {
    const blocks = planTurnBlocks([
      user("u1", "one"),
      step("s1", "shell"),
      {
        id: "s2",
        type: "assistant",
        time: { created: 1, completed: 2 },
        content: [{ type: "text", text: "" }, toolPart("c2", "read")],
      },
      user("u2", "two"),
      step("s3", "shell"),
    ]);
    expect(blocks.map((block) => block.kind)).toEqual([
      "message",
      "tool-group",
      "message",
      "tool-group",
    ]);
    const merged = blocks[1]!;
    if (merged.kind !== "tool-group") throw new Error("expected group");
    expect(merged.entries).toHaveLength(3); // thought + shell + read
  });

  it("failed and running tools stay visible in the merged summary", () => {
    const blocks = planTurnBlocks([
      user("u1", "go"),
      step("s1", "shell", "error"),
      step("s2", "read", "running"),
    ]);
    const group = blocks[1]!;
    if (group.kind !== "tool-group") throw new Error("expected group");
    const summary = summarizeToolGroup(
      group.entries.flatMap((entry) => (entry.kind === "tool" ? [entry.tool] : [])),
      group.entries.filter((entry) => entry.kind === "thought").length,
    );
    expect(summary.failed).toBe(1);
    expect(summary.active).toBe(1);
    expect(summary.status).toBe("error");
    expect(summary.statusText).toContain("1 failed");
    expect(summary.statusText).toContain("1 running");
  });

  it("whitespace-only text never hijacks the turn actions row", () => {
    const blocks = planTurnBlocks([
      user("u1", "go"),
      answer("a1", "Real narration."),
      {
        id: "s1",
        type: "assistant",
        time: { created: 1, completed: 2 },
        content: [{ type: "text", text: "  \n " }, toolPart("c1", "shell")],
      },
    ]);
    const actions = blocks.filter((block) => block.kind === "assistant-actions");
    expect(actions).toHaveLength(1);
    expect(actions[0]).toMatchObject({ message: { id: "a1" } });
  });

  it("failed assistant step with empty content surfaces its error", () => {
    const blocks = planTurnBlocks([
      user("u1", "go"),
      {
        id: "s1",
        type: "assistant",
        time: { created: 1, completed: 2 },
        content: [],
        error: { type: "provider.free-limit", message: "Free usage limit reached." },
      },
      { id: "i1", type: "idle", content: [], error: { message: "Free usage limit reached." } },
    ]);
    expect(blocks.map((block) => block.kind)).toEqual(["message", "assistant-error"]);
    const err = blocks[1]!;
    if (err.kind !== "assistant-error") throw new Error("expected error block");
    expect(err.errorText).toBe("Free usage limit reached.");
  });

  it("error also surfaces when the message has renderable content", () => {
    const blocks = planTurnBlocks([
      user("u1", "go"),
      {
        id: "s1",
        type: "assistant",
        time: { created: 1, completed: 2 },
        content: [{ type: "text", text: "Partial answer." }],
        error: { type: "provider", message: "Stream cut." },
      },
    ]);
    expect(blocks.some((b) => b.kind === "assistant-error")).toBe(true);
    expect(blocks.some((b) => b.kind === "assistant-part")).toBe(true);
  });

  it("internal system messages never render", () => {
    const blocks = planTurnBlocks([
      user("u1", "go"),
      answer("a1", "Done."),
      { id: "sys1", type: "system", content: [{ type: "text", text: "The environment you are running in is now: x" }] },
    ]);
    expect(blocks.some((b) => b.kind === "message" && b.message.id === "sys1")).toBe(false);
  });
});

describe("viewed images activity", () => {
  const imageRead = (name: string) =>
    tool({
      name: "read",
      state: {
        status: "completed",
        input: { filePath: `/tmp/${name}` },
        content: [{ type: "file", uri: `data:image/png;base64,AA==`, mime: "image/png", name }],
      },
    });

  it("labels image reads as Viewed N images", () => {
    const tools = [imageRead("a.png"), imageRead("b.png")];
    expect(isImageViewTool(tools[0]!)).toBe(true);
    expect(viewedImageFiles(tools[0]!)).toHaveLength(1);
    expect(summarizeToolGroup(tools).title).toBe("Viewed 2 images");
  });

  it("keeps plain file reads as reads", () => {
    const plain = tool({
      name: "read",
      state: { status: "completed", input: { filePath: "/tmp/a.ts" }, content: [{ type: "text", text: "x" }] },
    });
    expect(isImageViewTool(plain)).toBe(false);
    expect(summarizeToolGroup([plain]).title).toBe("1 read");
  });
});
