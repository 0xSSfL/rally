/**
 * Agent activity ledger panel (right browser panel): capped, scrubbed
 * history of Code Mode browser actions with observer flags and retry
 * guidance. Entries come from `lib/browserLedger`; this is presentation
 * only — clear/export are the caller's.
 */
import type { BrowserLedgerEntry } from "../lib/browserLedger";
import { Icon } from "./icons";

export function BrowserActivityPanel({
  entries,
  onBack,
  onClear,
  onExport,
}: {
  entries: readonly BrowserLedgerEntry[];
  onBack(): void;
  onClear(): void;
  onExport(): void;
}) {
  return (
    <section
      aria-label="Agent activity"
      className="flex max-h-[75%] shrink-0 flex-col border-b border-border bg-surface"
    >
      <div className="flex items-center gap-2 px-3 pt-2 pb-1">
        <button
          type="button"
          aria-label="Back to browser menu"
          onClick={onBack}
          className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground"
        >
          <Icon name="arrowLeft" className="size-3.5" />
        </button>
        <h2 className="flex-1 text-13 font-medium text-foreground">
          Agent activity
        </h2>
        <button
          type="button"
          disabled={entries.length === 0}
          onClick={onExport}
          className="rounded-md px-2 py-1 text-12 text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-50"
        >
          Export JSON
        </button>
        <button
          type="button"
          disabled={entries.length === 0}
          onClick={onClear}
          className="rounded-md px-2 py-1 text-12 text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-50"
        >
          Clear
        </button>
      </div>
      <p className="px-3 pb-2 text-11 text-muted">
        Code Mode browser actions for the current profile and session, newest
        first; cleared when either changes. Scrubbed page URL (query and
        fragment removed) and title are recorded; typed text and page content
        are not stored. MCP actions are not recorded yet.
      </p>
      <div className="flex flex-col gap-2 overflow-y-auto px-3 pb-3">
        {entries.length === 0 && (
          <p className="rounded-xl border border-border bg-raised/50 px-3 py-4 text-center text-12 text-muted">
            No Code Mode agent actions recorded for this profile and session
            yet. MCP actions are not recorded, so this can be empty even if
            the agent used the browser through MCP.
          </p>
        )}
        {[...entries].reverse().map((entry) => (
          <article
            key={entry.id}
            className="rounded-xl border border-border bg-raised/50 px-3 py-2.5"
          >
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className={`size-2 shrink-0 rounded-full ${entry.status === "success" ? "bg-success" : "bg-danger"}`}
              />
              <span className="min-w-0 flex-1 truncate text-13 font-medium text-foreground">
                {entry.op}
                {entry.errorCode ? (
                  <span className="font-normal text-muted">
                    {" "}
                    · {entry.errorCode}
                  </span>
                ) : null}
              </span>
              <span className="shrink-0 text-11 tabular-nums text-muted">
                {new Date(entry.time).toLocaleTimeString([], {
                  hour: "2-digit",
                  minute: "2-digit",
                  second: "2-digit",
                })}{" "}
                · {entry.durationMs} ms
              </span>
            </div>
            {(entry.title || entry.url) && (
              <p className="mt-1 truncate text-12 text-muted" title={entry.url}>
                {entry.title ? `${entry.title} — ` : ""}
                {entry.url}
              </p>
            )}
            <p className="mt-1 flex flex-wrap gap-x-2 text-11 tabular-nums text-muted">
              {entry.ref && <span>ref {entry.ref}</span>}
              {entry.changedCount !== undefined && (
                <span>
                  {entry.changedCount} changed · {entry.removedCount ?? 0}{" "}
                  removed
                  {entry.diffBytes !== undefined
                    ? ` · ${entry.diffBytes} B diff`
                    : ""}
                </span>
              )}
              <span>
                result {entry.resultBytes} B{entry.resultBytesCapped ? "+" : ""}
              </span>
              <span>{entry.source}</span>
            </p>
            {entry.flags.length > 0 && (
              <p className="mt-1.5 flex flex-wrap gap-1">
                {entry.flags.map((flag) => (
                  <span
                    key={flag}
                    className="rounded-full border border-border px-1.5 py-0.5 text-11 text-muted"
                  >
                    {flag.replaceAll("_", " ")}
                  </span>
                ))}
              </p>
            )}
            {entry.guidance && (
              <p className="mt-1.5 text-12 text-foreground/80">
                {entry.guidance}
              </p>
            )}
          </article>
        ))}
      </div>
    </section>
  );
}
