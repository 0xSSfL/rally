import { Link, useParams } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState, useMemo } from "react";

import { Composer, Transcript, type SendPayload } from "../components/chat";
import { Icon } from "../components/icons";
import { SubagentStatusChip } from "../components/SubagentStatus";
import { showLocalToast } from "../components/Notifications";
import { SandboxBadge } from "../components/SandboxBadge";
import { Button, ErrorState, Skeleton } from "../components/ui";
import { useSessionQueue } from "../hooks/useSessionQueue";
import {
  api,
  errorMessage,
  inboxItemText,
  interruptSession,
  listAllMessages,
  listMessages,
  renameSession,
  runSessionCommand,
  sendPrompt,
  setSessionModel,
  type MessageInfo,
  type ModelInfo,
  type SessionInfo,
} from "../lib/api";
import {
  downloadTextFile,
  exportFilename,
  sessionInfoToMarkdown,
} from "../lib/exportSession";
import { selectedEnvironment } from "../lib/environments";
import { isEventForSession, useLiveRefresh, useRemote } from "../lib/hooks";
import { sidebarChildStatus, subagentBannerHint } from "../lib/subagentPanel";
import { modelRefsDiffer } from "../lib/modelVariants";
import { isTurnRunning, replyBaseline, replySettled, type ReplyBaseline } from "../lib/format";
import { toggleHidden, togglePinned, useSessionPrefs } from "../lib/sessionPrefs";

export default function ThreadPage() {
  const { id } = useParams({ from: "/thread/$id" });
  // Keyed by session id: switching threads remounts the whole view, so
  // the new thread never renders the old thread's messages (scroll
  // restore/save, composer draft, find state all start from the new
  // thread's own state instead of racing the switch).
  return <ThreadPageView key={id} id={id} />;
}

/**
 * The thread view itself, keyed by an explicit session id. The route
 * wrapper above supplies the id from the URL; the root layout also
 * mounts this (inert) under the Settings modal when Settings was
 * opened from this thread, so the thread — at its remembered scroll
 * position — is what shows through the blurred backdrop instead of a
 * home screen, and closing Settings reveals it without a home flash.
 */
export function ThreadPageView({
  id,
  interactive = true,
}: {
  id: string;
  /**
   * False for the inert mount under the Settings modal: window listeners
   * (find, title-menu keys, composer inserts) must not claim events
   * meant for Settings. `inert` alone does not stop window listeners.
   */
  interactive?: boolean;
}) {
  // getSession/listModels degrade to null/[] on failure, which rendered
  // as a generic "Thread" title and a silently empty model picker. Load
  // through api() so failure is an error state with Retry.
  const {
    data: session,
    loading: sessionLoading,
    error: sessionError,
    reload: reloadSession,
  } = useRemote<SessionInfo | null>(
    () => api<SessionInfo | null>(`/session/${encodeURIComponent(id)}`),
    null,
    [id],
  );
  const {
    data: models,
    error: modelsError,
    reload: reloadModels,
  } = useRemote<ModelInfo[]>(
    async () => {
      const value = await api<unknown>("/model");
      return Array.isArray(value) ? (value as ModelInfo[]) : [];
    },
    [],
    [],
  );
  const {
    data: messages,
    loading: messagesLoading,
    error: messagesError,
    reload,
  } = useRemote<MessageInfo[]>(() => listMessages(id), [], [id]);
  // A subagent child knows its parent: fetch it for the banner/back link.
  const parentID = session?.parentID ?? null;
  const {
    data: parent,
    error: parentError,
    reload: reloadParent,
  } = useRemote<SessionInfo | null>(
    () =>
      parentID
        ? api<SessionInfo | null>(`/session/${encodeURIComponent(parentID)}`)
        : Promise.resolve(null),
    null,
    [parentID],
  );
  // Gate composer on first load only: SSE refreshes reload the session
  // during streaming and must never disable typing/focus.
  const sessionReady = session !== null;
  const queue = useSessionQueue(id);
  const [error, setError] = useState("");
  // Optimistic "a reply is on its way" flag, cleared once the turn settles.
  const [awaitingReply, setAwaitingReply] = useState(false);
  const replyBase = useRef<ReplyBaseline>({ completed: 0, idle: 0 });

  // No polling: SSE events for this session (or a child spawned from it)
  // trigger a max-wait-debounced reload; a reconnect reloads too, since
  // events emitted while the stream was down are gone. The session row
  // reloads with the transcript so a subagent's status/outcome flips
  // live (working → done/failed) without navigating away.
  const reloadAll = useCallback(() => {
    reload();
    reloadSession();
  }, [reload, reloadSession]);
  useLiveRefresh(reloadAll, true, { filter: (event) => isEventForSession(event, id) });

  const last = messages[messages.length - 1];
  const streaming = last?.type === "assistant" && last.time?.completed === undefined;
  const busy = awaitingReply || queue.items.length > 0 || streaming || isTurnRunning(session?.time);
  // Honest subagent status for the banner: a streaming/busy turn is
  // working; otherwise the session row decides (outcome, else unknown).
  const childStatus =
    session && parentID
      ? streaming || busy
        ? ("working" as const)
        : sidebarChildStatus(session, false)
      : null;
  const agentName =
    typeof session?.metadata?.agentName === "string"
      ? session.metadata.agentName
      : session?.agent;
  const parentTitle = parent?.title?.trim();

  // The optimistic flag clears when the inbox took the prompt (queued
  // behind a running turn) or when the awaited reply settles. Settled
  // is timestamp-based (replySettled), never message-count-based: a
  // capped transcript keeps its length across a turn, which left the
  // composer Stop button visible after a completed reply.
  useEffect(() => {
    if (!awaitingReply) return;
    if (queue.items.length > 0 || replySettled(messages, replyBase.current, session?.time)) {
      setAwaitingReply(false);
    }
  }, [awaitingReply, queue.items.length, messages, session?.time]);

  const onSend = useCallback(
    async ({ text, promptId, model, files, agents, skills, command }: SendPayload) => {
      setError("");
      replyBase.current = replyBaseline(messages, session?.time);
      setAwaitingReply(true);
      // A model/effort picked in the composer must actually apply to the
      // session, not just display. A variant-only change counts. Apply it
      // before prompting; a rejection is surfaced with the draft kept and
      // the variant is never silently downgraded to make the send pass.
      if (model && modelRefsDiffer(model, session?.model)) {
        try {
          await setSessionModel(id, model);
        } catch (cause) {
          setError(
            `Could not switch to ${model.providerID}/${model.id}` +
              `${model.variant ? ` (${model.variant})` : ""}: ${errorMessage(cause)}`,
          );
          setAwaitingReply(false);
          return false;
        }
      }
      // A server slash command executes on the session; it is never sent
      // as prompt text. Its failure keeps the draft (return false).
      if (command) {
        try {
          await runSessionCommand(id, command.name, command.text, { files, agents, skills });
        } catch (cause) {
          setError(`Could not run /${command.name}: ${errorMessage(cause)}`);
          setAwaitingReply(false);
          reload();
          return false;
        }
        reload();
        return true;
      }
      const sent = await sendPrompt(id, text, { id: promptId, files, agents, skills });
      if (!sent) {
        setError(
          model?.variant
            ? `Could not send with ${model.providerID}/${model.id} at ${model.variant} effort — ` +
                "the server did not accept it, and the effort was not changed for you. " +
                "Your draft is kept; pick another effort or check the connection."
            : "Could not send the message. Check the server connection.",
        );
        setAwaitingReply(false);
      }
      reload();
      return sent;
    },
    [id, messages, reload, session?.model, session?.time],
  );

  const onStop = useCallback(async () => {
    await interruptSession(id);
    setAwaitingReply(false);
    reload();
  }, [id, reload]);

  const [exporting, setExporting] = useState(false);
  const [titleMenuOpen, setTitleMenuOpen] = useState(false);
  const titleMenuTriggerRef = useRef<HTMLButtonElement>(null);
  const titleMenuRef = useRef<HTMLDivElement>(null);
  const closeTitleMenu = useCallback((restoreFocus = true) => {
    setTitleMenuOpen(false);
    if (restoreFocus) titleMenuTriggerRef.current?.focus();
  }, []);
  // Menu keyboard contract: focus lands on the first item, arrows/Home/
  // End move, Escape (handled below) closes and restores focus.
  useEffect(() => {
    if (titleMenuOpen) {
      titleMenuRef.current
        ?.querySelector<HTMLElement>('[role="menuitem"]')
        ?.focus();
    }
  }, [titleMenuOpen]);
  const [sessionPrefs, updateSessionPrefs] = useSessionPrefs();
  useEffect(() => {
    if (!interactive || !titleMenuOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        closeTitleMenu();
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, [contenteditable='true']")) return;
      const key = event.key.toLowerCase();
      if (key === "p") { updateSessionPrefs((prefs) => togglePinned(prefs, id)); setTitleMenuOpen(false); }
      if (key === "r") { renameCancelledRef.current = false; setTitleDraft(session?.title ?? ""); setRenaming(true); setTitleMenuOpen(false); }
      if (key === "a") { updateSessionPrefs((prefs) => toggleHidden(prefs, id)); setTitleMenuOpen(false); }
      if (key === "w") { window.open(`/thread/${id}`, "_blank"); setTitleMenuOpen(false); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [interactive, titleMenuOpen, id, session?.title, updateSessionPrefs, closeTitleMenu]);
  const [renaming, setRenaming] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const renameCancelledRef = useRef(false);
  const commitRename = async () => {
    if (renameCancelledRef.current) {
      renameCancelledRef.current = false;
      setRenaming(false);
      return;
    }
    const title = titleDraft.trim();
    setRenaming(false);
    if (!title || title === session?.title) return;
    try {
      await renameSession(id, title);
      reloadSession();
    } catch (cause) {
      setError(`Could not rename thread: ${errorMessage(cause)}`);
    }
  };
  // Export the session as Obsidian-friendly Markdown. Fetches the message
  // list fresh (every message, paged through the server cursor) rather than
  // exporting possibly-stale screen state; if that fetch fails, the loaded
  // transcript is still better than nothing. Saving is a blob download —
  // the dialog plugin has no save capability and there is no fs plugin
  // (see downloadTextFile).
  const onExport = useCallback(async () => {
    if (exporting) return;
    setExporting(true);
    setError("");
    try {
      const fresh = await listAllMessages(id).catch(() => null);
      const toExport = fresh && fresh.length > 0 ? fresh : messages;
      if (toExport.length === 0) {
        setError("Nothing to export yet — this thread has no messages.");
        return;
      }
      const filename = exportFilename(session?.title);
      downloadTextFile(filename, sessionInfoToMarkdown(session, id, toExport));
      showLocalToast({ title: "Exported session", body: filename });
    } catch {
      setError("Could not export this thread.");
    } finally {
      setExporting(false);
    }
  }, [exporting, id, messages, session]);

  const queued = queue.items.map((item) => ({ id: item.id, text: inboxItemText(item) }));
  const deliveredPromptIds = useMemo(
    () => new Set(messages.map((m) => m.id)),
    [messages],
  );

  return (
    <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
      <header className="relative z-20 flex min-h-12 min-w-0 shrink-0 items-center gap-2 border-b border-border px-3">
        {parentID ? (
          <Link
            to="/thread/$id"
            params={{ id: parentID }}
            aria-label="Back to parent thread"
            title={parentTitle ? `Back to ${parentTitle}` : "Back to parent thread"}
            className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
          >
            <Icon name="arrowLeft" className="size-4 rtl:-scale-x-100" />
          </Link>
        ) : (
          <Link
            to="/"
            aria-label="Back to conversation"
            className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
          >
            <Icon name="arrowLeft" className="size-4 rtl:-scale-x-100" />
          </Link>
        )}
        {renaming ? (
          <input
            autoFocus
            value={titleDraft}
            aria-label="Thread title"
            onChange={(event) => setTitleDraft(event.currentTarget.value)}
            onBlur={() => void commitRename()}
            onKeyDown={(event) => {
              if (event.key === "Enter") event.currentTarget.blur();
              if (event.key === "Escape") { renameCancelledRef.current = true; setRenaming(false); }
            }}
            className="h-8 min-w-0 flex-1 rounded-md border border-border bg-canvas px-2 text-sm font-medium text-foreground outline-none focus:border-accent/60"
          />
        ) : (
          <div className="relative min-w-0 flex-1">
            <h1 className="flex min-w-0 items-center">
              <button
                ref={titleMenuTriggerRef}
                type="button"
                aria-haspopup="menu"
                aria-expanded={titleMenuOpen}
                aria-label="Thread actions"
                onClick={() => setTitleMenuOpen((value) => !value)}
                className="flex min-w-0 items-center gap-1 rounded-full px-2.5 py-1 text-sm font-medium text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent"
              >
                {sessionLoading && !session ? (
                  <>
                    <span role="status" className="sr-only">Loading thread…</span>
                    <Skeleton className="h-3.5 w-40 max-w-full" />
                  </>
                ) : (
                  <span className="min-w-0 truncate">
                    {session?.title ?? (sessionLoading ? "Thread" : "Thread unavailable")}
                  </span>
                )}
                <Icon name="chevronDown" className="size-3.5 shrink-0 text-muted" />
              </button>
            </h1>
            {titleMenuOpen && (
              <>
                <div aria-hidden="true" className="fixed inset-0 z-menu" onClick={() => closeTitleMenu(false)} />
                <div
                  ref={titleMenuRef}
                  role="menu"
                  aria-label="Thread actions"
                  onKeyDown={(event) => {
                    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
                    event.preventDefault();
                    const items = Array.from(
                      titleMenuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [],
                    );
                    if (items.length === 0) return;
                    const current = items.indexOf(document.activeElement as HTMLElement);
                    const next =
                      event.key === "Home"
                        ? 0
                        : event.key === "End"
                          ? items.length - 1
                          : event.key === "ArrowDown"
                            ? (current + 1) % items.length
                            : (current - 1 + items.length) % items.length;
                    items[next]?.focus();
                  }}
                  className="absolute start-0 top-full z-popover mt-1 w-64 rounded-2xl border border-border bg-surface py-1.5 shadow-2xl"
                >
                  {([
                    { icon: "pin", label: sessionPrefs.pinned.has(id) ? "Unpin" : "Pin", shortcut: "P", action: () => updateSessionPrefs((prefs) => togglePinned(prefs, id)) },
                    { icon: "edit", label: "Rename", shortcut: "R", action: () => { renameCancelledRef.current = false; setTitleDraft(session?.title ?? ""); setRenaming(true); } },
                    { icon: "copy", label: "Copy title", shortcut: "", action: () => void navigator.clipboard?.writeText(session?.title ?? "") },
                    { icon: "external", label: "Open in new window", shortcut: "W", action: () => window.open(`/thread/${id}`, "_blank") },
                    { icon: "archive", label: sessionPrefs.hidden.has(id) ? "Unarchive (show in sidebar)" : "Archive (hide from sidebar)", shortcut: "A", action: () => updateSessionPrefs((prefs) => toggleHidden(prefs, id)) },
                  ] as const).map((item) => (
                    <button
                      key={item.label}
                      type="button"
                      role="menuitem"
                      onClick={() => { item.action(); setTitleMenuOpen(false); }}
                      className="flex w-full items-center gap-2.5 px-3 py-2 text-start text-13 text-foreground outline-none hover:bg-raised focus-visible:bg-raised"
                    >
                      <Icon name={item.icon} className="size-4 shrink-0 text-muted" />
                      <span className="min-w-0 flex-1 truncate">{item.label}</span>
                      {item.shortcut && <span className="shrink-0 text-11 text-muted">{item.shortcut}</span>}
                    </button>
                  ))}
                </div>
              </>
            )}
          </div>
        )}
        <SandboxBadge />
        <span
          className="hidden size-8 shrink-0 items-center justify-center gap-1 whitespace-nowrap rounded-md text-muted hover:bg-surface min-[700px]:flex"
          title={
            selectedEnvironment().id === "local"
              ? "Workspace on this PC (control) · providers configured here"
              : `Workspace in ${selectedEnvironment().name} · providers stay on this PC (control)`
          }
        >
          <Icon name={selectedEnvironment().id === "local" ? "monitor" : "globe"} className="size-3.5" />
          {selectedEnvironment().id === "local" ? <span className="sr-only">Local</span> : selectedEnvironment().name}
        </span>
        <button
          type="button"
          onClick={() => void onExport()}
          disabled={exporting}
          aria-label={exporting ? "Exporting session as Markdown" : "Share / export session as Markdown"}
          title={exporting ? "Exporting…" : "Share / export as Markdown"}
          className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-50"
        >
          <Icon name="share" className="size-[18px]" />
        </button>
      </header>
      {parentID && childStatus && (
        <div className="flex min-w-0 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b border-border bg-surface/60 px-3 py-2 text-xs text-muted">
          <span className="flex items-center gap-1.5 font-medium text-foreground">
            <Icon name="bot" className="size-3.5 shrink-0 opacity-70" />
            Subagent{agentName ? <span className="font-normal text-muted">· {agentName}</span> : null}
          </span>
          <SubagentStatusChip status={childStatus} />
          <span className="min-w-0 truncate">
            {parentError
              ? "Parent thread unavailable"
              : parentTitle
                ? `Parent: ${parentTitle}`
                : "Parent thread"}
          </span>
          {parentError && (
            <button
              type="button"
              onClick={reloadParent}
              className="shrink-0 rounded px-1.5 py-0.5 font-medium text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent"
            >
              Retry
            </button>
          )}
          <span className="w-full text-muted sm:w-auto sm:flex-1 sm:text-right">
            {subagentBannerHint(childStatus)}
          </span>
        </div>
      )}
      {!session && !sessionLoading ? (
        <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6">
          <ErrorState
            title="Could not load this thread"
            description={
              sessionError
                ? "The server did not answer, so this thread is unavailable — not empty."
                : "The server returned no session for this thread."
            }
            onRetry={reloadAll}
          />
        </div>
      ) : messagesLoading && messages.length === 0 ? (
        <div aria-busy="true" className="min-h-0 flex-1 overflow-y-auto px-6 py-8">
          <span role="status" className="sr-only">Loading messages…</span>
          <div className="mx-auto flex w-full max-w-2xl flex-col gap-6">
            {[0, 1, 2].map((row) => (
              <div key={row} className="flex flex-col gap-2">
                <Skeleton className="h-3.5 w-24" />
                <Skeleton className="h-3.5 w-full" />
                <Skeleton className="h-3.5 w-3/4" />
              </div>
            ))}
          </div>
        </div>
      ) : messagesError && messages.length === 0 ? (
        <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6">
          <ErrorState
            title="Could not load this thread's messages"
            description="The server did not answer, so the transcript is unknown — not empty."
            onRetry={reloadAll}
          />
        </div>
      ) : messages.length === 0 ? (
        <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6">
          <div className="text-center">
            <p className="text-sm font-medium text-foreground">No messages yet</p>
            <p className="mt-1 text-sm text-muted">
              {busy
                ? "Waiting for the reply…"
                : sessionReady
                  ? "Send the first message below to start this thread."
                  : "Waiting for the session to load…"}
            </p>
          </div>
        </div>
      ) : (
        <Transcript key={id} messages={messages} sessionID={id} onChildSettled={reload} directory={session?.location?.directory} busy={busy} interactive={interactive} />
      )}
      {/* The root font is 13px, so max-w-2xl is 546px and the composer's own
          --chat-content-max-width cap (46rem) is 598px — both below the
          composer's 600px "wide" density threshold, so wide (send hint, full
          effort label) was unreachable even with the right panel closed and
          its reserve cleared. On roomy windows widen this column to 672px,
          overriding the cap locally; when the panel reserves its column the
          available width still shrinks the composer into compact/tight. */}
      <div className="min-w-0 shrink-0 px-3 pb-5 pt-2 min-[900px]:px-6 min-[900px]:[--chat-content-max-width:720px]">
        <div className="mx-auto flex w-full max-w-2xl flex-col items-center gap-2 min-[900px]:max-w-[720px]">
          {modelsError && (
            <div className="w-full">
              <ErrorState
                compact
                title="Could not load models — the model picker is unavailable."
                onRetry={reloadModels}
              />
            </div>
          )}
          <Composer
            disabled={!sessionReady}
            voiceEnabled={interactive}
            interactive={interactive}
            contextKey={id}
            onSend={onSend}
            models={models}
            directory={session?.location?.directory}
            busy={busy}
            onStop={onStop}
            queued={queued}
            deliveredPromptIds={deliveredPromptIds}
            onCancelQueued={queue.cancel}
          />
          {error && (
            <div
              role="alert"
              className="flex w-full flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-danger/40 bg-surface px-3 py-2"
            >
              <p className="min-w-0 flex-1 text-sm text-foreground">{error}</p>
              <Button size="xs" variant="outline" onClick={() => setError("")}>
                Dismiss
              </Button>
            </div>
          )}
          {messagesError && messages.length > 0 && (
            <div className="w-full">
              <ErrorState
                compact
                title="Could not refresh — showing the last loaded transcript."
                onRetry={reloadAll}
              />
            </div>
          )}
        </div>
      </div>
    </main>
  );
}
