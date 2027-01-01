import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { Icon } from "../components/icons";
import { Badge, Card, Page, Row } from "../components/ui";
import { api, displayServerUrl, listPermissionsStrict } from "../lib/api";
import { safeDisplayText } from "../lib/displayEscape";
import { useLiveRefresh, useRemote } from "../lib/hooks";
import { parseThreads } from "./PullRequestsPage";

/**
 * Approvals (route `/approve-agent`, kept for old links).
 *
 * This page used to claim the server exposed no approval queue and showed
 * a dead "unknown" badge. That was wrong: `GET /api/permission/request`
 * is the cross-thread queue (the sidebar's needs-you badge already reads
 * it), and replies go to the same endpoint the in-thread permission card
 * uses. So this page is the real queue: every agent currently blocked
 * waiting for a person's OK, decidable here or in its thread.
 *
 * Approving is consequential and is never optimistic here: the row stays
 * until the server accepts the answer, and a failed reply says so.
 */

export interface ApprovalRequest {
  id: string;
  sessionID: string;
  action: string;
  resources: string[];
  save: string[];
  message: string | null;
}

function strings(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((entry): entry is string => typeof entry === "string")
    : [];
}

/** Parse `GET /api/permission/request`; rows without ids are dropped. */
export function parseApprovalRequests(raw: unknown): ApprovalRequest[] {
  if (!Array.isArray(raw)) return [];
  const requests: ApprovalRequest[] = [];
  for (const entry of raw) {
    if (entry === null || typeof entry !== "object") continue;
    const row = entry as Record<string, unknown>;
    if (typeof row.id !== "string" || typeof row.sessionID !== "string") continue;
    requests.push({
      id: row.id,
      sessionID: row.sessionID,
      action: typeof row.action === "string" && row.action ? row.action : "tool",
      resources: strings(row.resources),
      save: strings(row.save),
      message: typeof row.message === "string" && row.message ? row.message : null,
    });
  }
  return requests;
}

/** Plain words for what the agent wants to do (same verbs as the thread card). */
const ACTION_VERBS: Record<string, string> = {
  shell: "Run a command",
  bash: "Run a command",
  edit: "Change a file",
  write: "Write a file",
  read: "Read a file",
  external_directory: "Use a folder outside the project",
  webfetch: "Fetch a web page",
  websearch: "Search the web",
  todowrite: "Update the task list",
  question: "Ask you a question",
  skill: "Load a skill",
  task: "Start a subagent",
  doom_loop: "Repeat a tool call that looks stuck",
};

export function approvalSentence(request: ApprovalRequest): string {
  const verb =
    ACTION_VERBS[request.action] ?? `Use the “${safeDisplayText(request.action)}” tool`;
  const [first, ...rest] = request.resources;
  if (!first || first === "*") return `${verb}.`;
  const isCommand = request.action === "shell" || request.action === "bash";
  // Display-only masking/escaping, exactly like the thread card: a command
  // carrying a credential must not leak into this page or a screenshot.
  const shown = safeDisplayText(first);
  const target = isCommand
    ? shown.length > 80
      ? `${shown.slice(0, 80)}…`
      : shown
    : safeDisplayText(first.split(/[\\/]/).pop() ?? first);
  const more = rest.length > 0 ? ` and ${rest.length} more` : "";
  return `${verb}: ${target}${more}.`;
}

type Decision = "once" | "always" | "reject";

const TOUCH = "min-h-9 [@media(pointer:coarse)]:min-h-12";
const ACTION_LINK =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg border border-border px-3 text-sm text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent`;
const PRIMARY_BUTTON =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50`;

async function loadRequests(): Promise<ApprovalRequest[]> {
  // Strict variant: a failed check must not render as "nothing waiting".
  return parseApprovalRequests(await listPermissionsStrict());
}

async function loadThreadTitles(): Promise<Record<string, string>> {
  const threads = parseThreads(await api<unknown>("/session?limit=100&order=desc"));
  const titles: Record<string, string> = {};
  for (const thread of threads) {
    if (thread.title) titles[thread.id] = thread.title;
  }
  return titles;
}

function SkeletonRows() {
  return (
    <div role="status" aria-label="Loading approval requests" className="space-y-3 py-1">
      <span className="sr-only">Loading approval requests…</span>
      {["w-2/3", "w-1/2"].map((width, index) => (
        <div key={index} className="rounded-lg border border-border p-3" aria-hidden="true">
          <span className={`block h-3 animate-pulse rounded-sm bg-raised motion-reduce:animate-none ${width}`} />
          <span className="mt-2 block h-3 w-1/3 animate-pulse rounded-sm bg-raised motion-reduce:animate-none" />
          <span className="mt-3 block h-8 w-40 animate-pulse rounded-lg bg-raised motion-reduce:animate-none" />
        </div>
      ))}
    </div>
  );
}

export default function ApproveAgentPage() {
  const queue = useRemote<ApprovalRequest[] | null>(loadRequests, null, []);
  const titles = useRemote<Record<string, string>>(loadThreadTitles, {}, []);
  const server = useRemote(displayServerUrl, "", []);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [answeredIds, setAnsweredIds] = useState<ReadonlySet<string>>(new Set());
  const [replyError, setReplyError] = useState<string | null>(null);
  const [decided, setDecided] = useState<string | null>(null);

  // The queue is live: a request asked or answered in a thread (or another
  // client) refreshes this page over the shared event stream, no polling.
  useLiveRefresh(queue.reload, true, {
    filter: (event) => event.type.startsWith("permission."),
  });

  const requests = queue.data ?? [];
  const firstLoad = queue.loading && queue.data === null;

  const reply = (request: ApprovalRequest, decision: Decision) => {
    if (busyId) return;
    setBusyId(request.id);
    setReplyError(null);
    setDecided(null);
    void api<unknown>(
      `/session/${encodeURIComponent(request.sessionID)}/permission/${encodeURIComponent(request.id)}/reply`,
      { method: "POST", body: { decision } },
    )
      .then(() => {
        // Row stays until reload lands; lock it so a second contradictory
        // decision cannot be sent in that window.
        setAnsweredIds((prev) => new Set(prev).add(request.id));
        setDecided(
          decision === "reject"
            ? "Denied. The agent was told no and the thread can continue another way."
            : decision === "always"
              ? "Allowed, and remembered for matching requests. The agent is continuing."
              : "Allowed once. The agent is continuing.",
        );
        queue.reload();
      })
      .catch((cause: unknown) => {
        setReplyError(
          `Couldn’t send your answer — the request is still waiting. ${
            cause instanceof Error ? cause.message : String(cause)
          }`,
        );
        queue.reload();
      })
      .finally(() => setBusyId(null));
  };

  return (
    <Page
      eyebrow="Agents"
      title="Approvals"
      description="Agents blocked waiting for your OK, across every thread on this server. The same requests appear as permission cards inside their thread — answering in either place answers both."
      actions={
        <button
          type="button"
          onClick={queue.reload}
          disabled={queue.loading}
          className={PRIMARY_BUTTON}
        >
          <Icon
            name="refresh"
            className={`size-4 ${queue.loading ? "animate-spin motion-reduce:animate-none" : ""}`}
          />
          {queue.loading ? "Refreshing…" : "Refresh"}
        </button>
      }
    >
      <div className="mx-auto max-w-3xl space-y-5">
        <Card
          title={
            requests.length > 0
              ? `Waiting for you (${requests.length})`
              : "Waiting for you"
          }
          description="Allow once lets this one action run. Always allow also remembers matching requests, when the agent offers patterns to remember. Deny stops this action; the agent can try another way."
        >
          {decided && (
            <p
              role="status"
              className="mb-3 flex items-center gap-2 rounded-lg border border-success/40 bg-success/10 px-3 py-2 text-sm text-foreground"
            >
              <Icon name="check" className="size-4 shrink-0 text-success" />
              {decided}
            </p>
          )}
          {replyError && (
            <p
              role="alert"
              className="mb-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
            >
              {replyError}
            </p>
          )}
          {queue.error && queue.data !== null && (
            <p
              role="alert"
              className="mb-3 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
            >
              <span>Refresh failed — this list may be stale. {queue.error}</span>
              <button
                type="button"
                onClick={queue.reload}
                className="font-medium underline outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                Retry
              </button>
            </p>
          )}

          {firstLoad ? (
            <SkeletonRows />
          ) : queue.error && queue.data === null ? (
            <div role="alert" className="px-2 py-8 text-center">
              <Icon name="alertTriangle" className="mx-auto size-6 text-danger" />
              <h3 className="mt-3 text-sm font-medium text-foreground">
                Couldn’t check for approval requests
              </h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                The server didn’t answer, so rally can’t say whether an agent is waiting
                on you. Check your threads if something looks stuck.
              </p>
              <p className="mx-auto mt-2 max-w-md break-words text-11 text-muted">
                {queue.error}
              </p>
              <button type="button" onClick={queue.reload} className={`${PRIMARY_BUTTON} mt-4`}>
                <Icon name="refresh" className="size-4" />
                Retry
              </button>
            </div>
          ) : requests.length === 0 ? (
            <div className="px-2 py-8 text-center">
              <Icon name="shield" className="mx-auto size-6 text-muted" />
              <h3 className="mt-3 text-sm font-medium text-foreground">
                Nothing waiting for approval
              </h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                No agent on this server is blocked on your OK right now. When one asks,
                it appears here and in its thread.
              </p>
              <div className="mt-4 flex justify-center">
                <Link to="/" className={ACTION_LINK}>
                  Back to threads
                </Link>
              </div>
            </div>
          ) : (
            <ul className="space-y-3">
              {requests.map((request) => {
                const busy = busyId === request.id;
                const threadTitle = titles.data[request.sessionID];
                return (
                  <li
                    key={request.id}
                    className="rounded-xl border border-warning/40 bg-surface p-4"
                  >
                    <div className="flex items-start gap-2.5">
                      <Icon name="shield" className="mt-0.5 size-4 shrink-0 text-warning" />
                      <div className="min-w-0 flex-1">
                        <p className="text-sm text-foreground">
                          <span className="font-medium">Permission needed.</span>{" "}
                          <span dir="auto">{approvalSentence(request)}</span>
                        </p>
                        <p className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-11 text-muted">
                          <span>The agent is waiting for your OK in</span>
                          <Link
                            to="/thread/$id"
                            params={{ id: request.sessionID }}
                            className="max-w-64 truncate font-medium text-accent underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-accent"
                          >
                            {threadTitle ?? "its thread"}
                          </Link>
                          <Badge tone="muted">{safeDisplayText(request.action)}</Badge>
                        </p>
                        {request.message && (
                          <p dir="auto" className="mt-1 text-sm text-muted">
                            {safeDisplayText(request.message)}
                          </p>
                        )}
                        {(request.resources.length > 0 || request.save.length > 0) && (
                          <details className="mt-2 text-sm text-muted">
                            <summary className="cursor-pointer select-none outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent">
                              Details
                            </summary>
                            <dl className="mt-2 space-y-1.5">
                              {request.resources.length > 0 && (
                                <div className="flex gap-2">
                                  <dt className="shrink-0 font-medium text-foreground">Target</dt>
                                  <dd className="min-w-0">
                                    {request.resources.map((resource) => (
                                      <span
                                        key={resource}
                                        dir="ltr"
                                        title={safeDisplayText(resource)}
                                        className="bidi-isolate block break-all font-mono text-11"
                                      >
                                        {safeDisplayText(resource)}
                                      </span>
                                    ))}
                                  </dd>
                                </div>
                              )}
                              {request.save.length > 0 && (
                                <div className="flex gap-2">
                                  <dt className="shrink-0 font-medium text-foreground">Always</dt>
                                  <dd className="min-w-0">
                                    remembers{" "}
                                    {request.save.map((pattern) => (
                                      <span
                                        key={pattern}
                                        dir="ltr"
                                        className="bidi-isolate break-all font-mono text-11"
                                      >
                                        {safeDisplayText(pattern)}{" "}
                                      </span>
                                    ))}
                                  </dd>
                                </div>
                              )}
                            </dl>
                          </details>
                        )}
                      </div>
                    </div>
                    <div className="mt-3 flex flex-wrap gap-2 ps-6">
                      <button
                        type="button"
                        disabled={busyId !== null || answeredIds.has(request.id)}
                        onClick={() => reply(request, "once")}
                        className={PRIMARY_BUTTON}
                      >
                        {busy ? "Sending…" : "Allow once"}
                      </button>
                      {request.save.length > 0 && (
                        <button
                          type="button"
                          disabled={busyId !== null || answeredIds.has(request.id)}
                          onClick={() => reply(request, "always")}
                          title={`Always allow: ${safeDisplayText(request.save.join(", "))}`}
                          className={ACTION_LINK}
                        >
                          Always allow
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={busyId !== null || answeredIds.has(request.id)}
                        onClick={() => reply(request, "reject")}
                        className={`${ACTION_LINK} text-danger`}
                      >
                        Deny
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </Card>

        <Card
          title="This server"
          description="The queue above is this server's. Approvals on another machine live on that machine's rally."
        >
          <Row label="Server">
            <span dir="ltr" className="bidi-isolate break-all font-mono text-11 text-muted">
              {server.loading
                ? "checking…"
                : server.error
                  ? "couldn’t be read"
                  : server.data || "—"}
            </span>
          </Row>
          <Row label="Queue" hint="Live — updates when a request is asked or answered.">
            <span className="text-sm text-foreground">
              {firstLoad
                ? "checking…"
                : queue.error && queue.data === null
                  ? "couldn’t be checked"
                  : requests.length === 0
                    ? "empty"
                    : `${requests.length} waiting`}
            </span>
          </Row>
        </Card>
      </div>
    </Page>
  );
}
