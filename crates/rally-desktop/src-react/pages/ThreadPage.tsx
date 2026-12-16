import { Link, useParams } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";

import { Composer, Transcript, type SendPayload } from "../components/chat";
import { Icon } from "../components/icons";
import { useSessionQueue } from "../hooks/useSessionQueue";
import {
  getSession,
  inboxItemText,
  interruptSession,
  listMessages,
  listModels,
  sendPrompt,
  type MessageInfo,
  type SessionInfo,
} from "../lib/api";
import { useLiveRefresh, useRemote } from "../lib/hooks";

export default function ThreadPage() {
  const { id } = useParams({ from: "/thread/$id" });
  const { data: session } = useRemote<SessionInfo | null>(() => getSession(id), null, [id]);
  const { data: models } = useRemote(listModels, [], []);
  const { data: messages, reload } = useRemote<MessageInfo[]>(() => listMessages(id), [], [id]);
  const queue = useSessionQueue(id);
  const [error, setError] = useState("");
  // Optimistic "a reply is on its way" flag, cleared once the turn settles.
  const [awaitingReply, setAwaitingReply] = useState(false);
  const replyBaseline = useRef(0);

  // No polling: SSE events trigger a debounced reload of the transcript.
  useLiveRefresh(reload, true);

  const last = messages[messages.length - 1];
  const streaming = last?.type === "assistant" && last.time?.completed === undefined;
  const busy = awaitingReply || queue.items.length > 0 || streaming;

  // The optimistic flag clears when the inbox took the prompt (queued behind a
  // running turn) or when a new assistant message has completed.
  useEffect(() => {
    if (!awaitingReply) return;
    if (queue.items.length > 0) {
      setAwaitingReply(false);
      return;
    }
    if (
      messages.length > replyBaseline.current &&
      last?.type === "assistant" &&
      last.time?.completed !== undefined
    ) {
      setAwaitingReply(false);
    }
  }, [awaitingReply, queue.items.length, messages.length, last]);

  const onSend = useCallback(
    async ({ text }: SendPayload) => {
      setError("");
      replyBaseline.current = messages.length;
      setAwaitingReply(true);
      const result = await sendPrompt(id, text);
      if (result === null) {
        setError("Could not send the message. Check the server connection.");
        setAwaitingReply(false);
      }
      reload();
    },
    [id, messages.length, reload],
  );

  const onStop = useCallback(async () => {
    await interruptSession(id);
    setAwaitingReply(false);
    reload();
  }, [id, reload]);

  const queued = queue.items.map((item) => ({ id: item.id, text: inboxItemText(item) }));

  return (
    <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
      <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border px-4">
        <Link
          to="/"
          aria-label="Back to conversation"
          className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
        >
          <Icon name="arrowLeft" className="size-4" />
        </Link>
        <h1 className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
          {session?.title ?? "Thread"}
        </h1>
        {session?.agent && <span className="text-xs text-muted">{session.agent}</span>}
      </header>
      <Transcript messages={messages} />
      <div className="shrink-0 px-6 pb-5 pt-2">
        <div className="mx-auto flex max-w-2xl flex-col items-center gap-2">
          <Composer
            onSend={onSend}
            models={models}
            directory={session?.location?.directory}
            busy={busy}
            onStop={onStop}
            queued={queued}
            onCancelQueued={queue.cancel}
          />
          {error && <p className="text-sm text-muted">{error}</p>}
        </div>
      </div>
    </main>
  );
}
