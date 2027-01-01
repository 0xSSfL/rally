/**
 * One extra tiled thread beside the primary (route) thread. Reuses the
 * same Transcript/Composer as the thread page, scoped to its own session:
 * live reloads filter to this session, the composer context key is this
 * session, and sending goes through the same sendPrompt path. The header
 * carries the tile controls (promote to main, close); focus is owned by
 * the root layout, which rings the focused tile.
 */
import { useCallback, useEffect, useRef, useState, useMemo } from "react";

import { useSessionQueue } from "../hooks/useSessionQueue";
import {
  errorMessage,
  getSession,
  inboxItemText,
  interruptSession,
  listMessages,
  listModels,
  runSessionCommand,
  sendPrompt,
  setSessionModel,
  type MessageInfo,
  type SessionInfo,
} from "../lib/api";
import { isEventForSession, useLiveRefresh, useRemote } from "../lib/hooks";
import { modelRefsDiffer } from "../lib/modelVariants";
import { isTurnRunning, replyBaseline, replySettled, type ReplyBaseline } from "../lib/format";
import { Composer, Transcript, type SendPayload } from "./chat";
import { Icon } from "./icons";

export function ThreadTile({
  sessionId,
  title,
  focused,
  onFocus,
  onClose,
  onPromote,
}: {
  sessionId: string;
  /** Sidebar title, shown until the session itself loads. */
  title?: string;
  focused: boolean;
  onFocus: () => void;
  onClose: () => void;
  onPromote: () => void;
}) {
  const { data: session, reload: reloadSession } = useRemote<SessionInfo | null>(
    () => getSession(sessionId),
    null,
    [sessionId],
  );
  const { data: models } = useRemote(listModels, [], []);
  const {
    data: messages,
    error: messagesError,
    reload,
  } = useRemote<MessageInfo[]>(() => listMessages(sessionId), [], [sessionId]);
  const queue = useSessionQueue(sessionId);
  const [error, setError] = useState("");
  const [awaitingReply, setAwaitingReply] = useState(false);
  const replyBase = useRef<ReplyBaseline>({ completed: 0, idle: 0 });

  // Session row reloads with the transcript (like ThreadPage) so
  // busy/idle flips live; a frozen snapshot would stick Stop forever.
  const reloadAll = useCallback(() => {
    reload();
    reloadSession();
  }, [reload, reloadSession]);
  useLiveRefresh(reloadAll, true, {
    filter: (event) => isEventForSession(event, sessionId),
  });

  const last = messages[messages.length - 1];
  const streaming = last?.type === "assistant" && last.time?.completed === undefined;
  const busy =
    awaitingReply || queue.items.length > 0 || streaming || isTurnRunning(session?.time);

  // Clear the optimistic flag when the awaited reply settles (or the
  // inbox took the prompt) — without this the tile's Stop button stayed
  // visible forever after a completed reply.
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
      // Apply a picked model/effort (variant-only changes included) to
      // this tile's session before prompting. A rejection is surfaced
      // with the draft kept; the variant is never silently downgraded.
      if (model && modelRefsDiffer(model, session?.model)) {
        try {
          await setSessionModel(sessionId, model);
        } catch (cause) {
          setError(
            `Could not switch to ${model.providerID}/${model.id}` +
              `${model.variant ? ` (${model.variant})` : ""}: ${errorMessage(cause)}`,
          );
          setAwaitingReply(false);
          return false;
        }
      }
      // A server slash command executes on this tile's session, never as
      // prompt text; failure keeps the draft (return false).
      if (command) {
        try {
          await runSessionCommand(sessionId, command.name, command.text, {
            files,
            agents,
            skills,
          });
        } catch (cause) {
          setError(`Could not run /${command.name}: ${errorMessage(cause)}`);
          setAwaitingReply(false);
          reload();
          return false;
        }
        reload();
        return true;
      }
      const sent = await sendPrompt(sessionId, text, { id: promptId, files, agents, skills });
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
    [sessionId, reload, session?.model, session?.time, messages],
  );

  const onStop = useCallback(async () => {
    await interruptSession(sessionId);
    setAwaitingReply(false);
    reload();
  }, [sessionId, reload]);

  const queued = queue.items.map((item) => ({ id: item.id, text: inboxItemText(item) }));
  const deliveredPromptIds = useMemo(
    () => new Set(messages.map((m) => m.id)),
    [messages],
  );
  const label = session?.title ?? title ?? "Thread";

  return (
    <section
      data-tile-id={sessionId}
      aria-label={`Tiled thread: ${label}`}
      onMouseDownCapture={onFocus}
      onFocusCapture={onFocus}
      className={`flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas ${
        focused ? "shadow-[inset_0_0_0_1px_var(--color-accent)]" : ""
      }`}
    >
      <header className="flex h-10 min-w-0 shrink-0 items-center gap-1 border-b border-border px-2">
        <Icon name="split" className="size-3.5 shrink-0 text-muted" />
        <h2 className="min-w-0 flex-1 truncate text-xs font-medium text-foreground" title={label}>
          {label}
        </h2>
        {session?.agent && (
          <span className="hidden shrink-0 text-3xs text-muted min-[1400px]:block">
            {session.agent}
          </span>
        )}
        <button
          type="button"
          onClick={onPromote}
          title="Make this the main thread (the current main becomes a tile)"
          aria-label={`Make ${label} the main thread`}
          className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
        >
          <Icon name="expand" className="size-3.5" />
        </button>
        <button
          type="button"
          onClick={onClose}
          title="Close tile"
          aria-label={`Close tile ${label}`}
          className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
        >
          <Icon name="x" className="size-3.5" />
        </button>
      </header>
      <Transcript key={sessionId} messages={messages} sessionID={sessionId} onChildSettled={reload} directory={session?.location?.directory} busy={busy} interactive={focused} />
      <div className="min-w-0 shrink-0 px-2 pb-3 pt-1">
        <div className="mx-auto flex w-full max-w-2xl flex-col items-center gap-1">
          <Composer
            voiceEnabled
            interactive={focused}
            contextKey={sessionId}
            onSend={onSend}
            models={models}
            directory={session?.location?.directory}
            busy={busy}
            onStop={onStop}
            queued={queued}
            deliveredPromptIds={deliveredPromptIds}
            onCancelQueued={queue.cancel}
          />
          {error && <p className="text-xs text-muted">{error}</p>}
          {messagesError && (
            <p className="text-xs text-muted" role="status">
              Could not refresh this tile — showing the last loaded transcript.
            </p>
          )}
        </div>
      </div>
    </section>
  );
}
