#!/usr/bin/env node
/**
 * Browser agent benchmark — deterministic fake-desktop fixture.
 *
 * HONESTY LABEL: this does NOT drive a real webview. It drives the real
 * `BrowserAgentAttach` round trip (event -> command RPC -> executor ->
 * result RPC, serialized) with a deterministic in-memory fixture page as
 * the executor, shaped like the desktop pane's outputs (tab state,
 * snapshot content capped ~6k chars, action diffs `changed`/`removed`).
 * It measures attach-layer + ledger-record overhead and result payload
 * bytes only — not page-load/guest-script time, and not React rendering
 * of the activity panel. `--ledger steady` additionally keeps one
 * ledger at its cap across rounds with a subscriber that copies the
 * entries array on every record (what the pane's state mirror does,
 * minus the render), so cap eviction + copy are measured too; plain
 * `--ledger on` uses a fresh empty ledger per round, no subscriber.
 * Real-host proof still needs the desktop app.
 *
 * Usage: node scripts/browser-bench/run.mjs [--rounds N]
 *        [--ledger on|off|steady] [--out results/name.json]
 *        [--label baseline]
 * Requires Node >= 22.6 (imports the TypeScript source directly).
 * `--ledger on|steady` only takes effect when the ledger module exists;
 * on pre-ledger code it is reported as unavailable, never faked. (This
 * script was added in the ledger branch; the baseline result is this
 * script run against pre-ledger main, not a script that existed there.)
 */
import { writeFileSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..", "..");
const lib = join(repo, "crates/rally-desktop/src-react/lib");

const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, arg, i, all) => {
    if (arg.startsWith("--")) pairs.push([arg.slice(2), all[i + 1]]);
    return pairs;
  }, []),
);
const ROUNDS = Number(args.rounds ?? 40);
const LEDGER_MODE = args.ledger ?? "on"; // on | off | steady
const WANT_LEDGER = LEDGER_MODE !== "off";
const STEADY = LEDGER_MODE === "steady";
const LABEL = args.label ?? "run";

// The desktop sources use bundler-style extensionless imports; teach
// Node's resolver to append .ts so the real modules load unmodified.
import { register } from "node:module";
register(
  "data:text/javascript," +
    encodeURIComponent(`
      export async function resolve(specifier, context, next) {
        if (specifier.startsWith("./") || specifier.startsWith("../")) {
          try { return await next(specifier, context); }
          catch { return next(specifier + ".ts", context); }
        }
        return next(specifier, context);
      }`),
);
const { BrowserAgentAttach } = await import(join(lib, "browserAgent.ts"));
let ledgerModule = null;
if (existsSync(join(lib, "browserLedger.ts"))) {
  ledgerModule = await import(join(lib, "browserLedger.ts"));
}
const ledgerAvailable = Boolean(ledgerModule?.BrowserLedger);
const ledgerEnabled = WANT_LEDGER && ledgerAvailable;

// Steady-state variant: one ledger shared across rounds, prefilled to
// its cap, with a subscriber copying the entries array per record —
// the pane's mirror cost (cap eviction + copy), excluding React render.
let steadyLedger = null;
let steadyCopy = [];
if (STEADY && ledgerEnabled) {
  steadyLedger = new ledgerModule.BrowserLedger();
  const cap = ledgerModule.BROWSER_LEDGER_CAP ?? 200;
  for (let i = 0; i < cap; i++) {
    steadyLedger.record({
      time: i,
      op: "snapshot",
      source: "codemode",
      durationMs: 1,
      afterUrl: "https://fixture.test/home",
      afterTitle: "Fixture Home",
      outcome: { type: "success", value: { ok: true } },
    });
  }
  steadyLedger.subscribe(() => {
    steadyCopy = [...steadyLedger.entries()];
  });
}

/* ---------------- deterministic fixture page ---------------- */
// A fixed page model: 140 elements, a button that reveals a status line,
// a text field. Snapshot serializes refs+labels like the guest script;
// actions return diffs (`changed` lines + `removed` count) like the pane.
function makeFixture() {
  const elements = Array.from({ length: 140 }, (_, i) => ({
    ref: `e${i + 1}`,
    role: i % 7 === 0 ? "button" : i % 5 === 0 ? "textbox" : "text",
    label: `Fixture item ${i + 1} with some descriptive label text`,
  }));
  const page = {
    url: "about:blank",
    title: "",
    generation: 0,
    open: false,
    clicked: false,
    filled: false,
  };
  const tab = () => ({
    id: "tab_1",
    url: page.url,
    title: page.title,
    loading: false,
    canGoBack: false,
    canGoForward: false,
    generation: page.generation,
  });
  const snapshotContent = () =>
    elements
      .map((el) => `[ref=${el.ref}] ${el.role} "${el.label}"`)
      .join("\n")
      .slice(0, 6000);

  async function execute(command) {
    const action = command.action;
    switch (action.type) {
      case "tabs.open":
      case "navigate":
        page.url = action.url;
        page.title = action.url.includes("form") ? "Fixture Form" : "Fixture Home";
        page.generation += 1;
        page.open = true;
        page.clicked = false;
        return { value: tab() };
      case "snapshot":
        return { value: { tab: tab(), content: snapshotContent(), truncated: true } };
      case "find": {
        const hits = elements.filter((el) => el.label.includes(action.text ?? ""));
        return {
          value: {
            tab: tab(),
            content: hits.map((el) => `[ref=${el.ref}] ${el.role} "${el.label}"`).join("\n"),
            truncated: false,
          },
        };
      }
      case "click":
        page.clicked = true;
        return {
          value: {
            ...tab(),
            changed: [
              '[ref=e141] status "Saved. Reference FIX-2026-001 confirmed."',
              '[ref=e1] button "Fixture item 1 with some descriptive label text" (pressed)',
            ],
            removed: 1,
          },
        };
      case "fill":
        page.filled = true; // text is used, never echoed back
        return { value: { ...tab(), changed: ['[ref=e6] textbox "Name" (filled)'], removed: 0 } };
      case "wait":
        // Deterministic readiness: true once the click landed.
        return { value: { ...tab(), matched: page.clicked } };
      default:
        throw { code: "unsupported", message: `fixture has no ${action.type}` };
    }
  }
  return { execute, getState: () => ({ tabs: page.open ? [tab()] : [], focusedTabID: page.open ? "tab_1" : null }) };
}

/* ---------------- driver over the real attach layer ---------------- */
const TASKS = [
  { op: "tabs.open", action: { type: "tabs.open", url: "https://fixture.test/home" } },
  { op: "snapshot", action: { type: "snapshot", tabID: "tab_1" } },
  { op: "find", action: { type: "find", tabID: "tab_1", text: "item 42" } },
  { op: "click", action: { type: "click", tabID: "tab_1", ref: "e1" } },
  { op: "fill", action: { type: "fill", tabID: "tab_1", ref: "e6", text: "bench-secret-value" } },
  { op: "wait", action: { type: "wait", tabID: "tab_1", text: "Saved" } },
  { op: "navigate", action: { type: "navigate", tabID: "tab_1", url: "https://fixture.test/form" } },
  { op: "snapshot", action: { type: "snapshot", tabID: "tab_1" } },
];

async function runRound() {
  const fixture = makeFixture();
  const handlers = new Set();
  const pending = new Map(); // requestID -> {action, resolve, startedAt}
  let ledger = null;
  const deps = {
    connectionID: "bench-conn",
    rpc: (method, input) => {
      if (method === "attach") return new Promise(() => {}); // long-lived
      if (method === "command") {
        const entry = pending.get(input.requestID);
        return Promise.resolve({ output: { action: entry.action, generation: 1, files: [] } });
      }
      if (method === "result") {
        const entry = pending.get(input.requestID);
        entry?.resolve({ outcome: input.outcome, ms: performance.now() - entry.startedAt });
        return Promise.resolve({ output: null });
      }
      return Promise.resolve({ output: null });
    },
    subscribe: (handler) => {
      handlers.add(handler);
      return () => handlers.delete(handler);
    },
    execute: fixture.execute,
    getState: fixture.getState,
  };
  if (ledgerEnabled) {
    ledger = steadyLedger ?? new ledgerModule.BrowserLedger();
    deps.onLedgerEntry = (entry) => ledger.record(entry);
  }
  const attach = new BrowserAgentAttach(deps);
  attach.start("bench-session");
  const emit = (payload) =>
    handlers.forEach((h) =>
      h(JSON.stringify({ id: "evt", type: "rpc.experimental.browser.control", data: payload })),
    );
  emit({ type: "attached", connectionID: "bench-conn" });

  const results = [];
  for (const [index, task] of TASKS.entries()) {
    const requestID = `req-${index}`;
    const done = new Promise((resolve) => {
      pending.set(requestID, { action: task.action, resolve, startedAt: performance.now() });
    });
    emit({ type: "command", connectionID: "bench-conn", requestID });
    const { outcome, ms } = await done;
    const bytes = Buffer.byteLength(JSON.stringify(outcome), "utf8");
    results.push({ op: task.op, ms, bytes, ok: outcome.type === "success" });
  }
  attach.stop();
  return { results, ledgerEntries: ledger ? ledger.entries().length : 0 };
}

const median = (xs) => {
  const sorted = [...xs].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
};

// Warm-up round (JIT/module caches) is not counted.
await runRound();
const perOp = new Map();
let totalOk = 0;
let total = 0;
let ledgerEntries = 0;
const wallStart = performance.now();
for (let round = 0; round < ROUNDS; round++) {
  const { results, ledgerEntries: count } = await runRound();
  ledgerEntries = count;
  for (const r of results) {
    if (!perOp.has(r.op)) perOp.set(r.op, { ms: [], bytes: [], ok: 0, n: 0 });
    const bucket = perOp.get(r.op);
    bucket.ms.push(r.ms);
    bucket.bytes.push(r.bytes);
    bucket.ok += r.ok ? 1 : 0;
    bucket.n += 1;
    totalOk += r.ok ? 1 : 0;
    total += 1;
  }
}
const wallMs = performance.now() - wallStart;

const ops = {};
for (const [op, b] of perOp) {
  ops[op] = {
    n: b.n,
    medianMs: Number(median(b.ms).toFixed(3)),
    meanMs: Number((b.ms.reduce((a, x) => a + x, 0) / b.ms.length).toFixed(3)),
    medianBytes: median(b.bytes),
    approxTokens: Math.round(median(b.bytes) / 4),
    successRate: b.ok / b.n,
  };
}
const report = {
  label: LABEL,
  harness: "fake-desktop fixture through real BrowserAgentAttach (not a real webview)",
  node: process.version,
  rounds: ROUNDS,
  tasksPerRound: TASKS.length,
  ledger: {
    mode: LEDGER_MODE,
    requested: WANT_LEDGER,
    available: ledgerAvailable,
    enabled: ledgerEnabled,
    // Steady mode: entries recorded per round (ledger stays at cap);
    // otherwise the fresh per-round ledger's final size.
    entriesPerRound: STEADY && ledgerEnabled ? TASKS.length : ledgerEntries,
    ...(STEADY && ledgerEnabled
      ? { steadySize: steadyLedger.entries().length, copiedEntries: steadyCopy.length }
      : {}),
  },
  wallMs: Number(wallMs.toFixed(1)),
  successRate: totalOk / total,
  ops,
};
console.log(JSON.stringify(report, null, 2));
if (args.out) {
  const out = join(here, args.out);
  writeFileSync(out, JSON.stringify(report, null, 2) + "\n");
  console.error(`wrote ${out}`);
}
