import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import { Composer, Hero, type SendPayload } from "../components/chat";
import {
  activeProjectLocation,
  createSession,
  errorMessage,
  getActiveProjectId,
  listModels,
  listProjects,
  runSessionCommand,
  sendPrompt,
} from "../lib/api";
import { NEW_THREAD_EVENT, storedNewThreadNonce } from "../lib/newThread";
import { useRemote } from "../lib/hooks";
import { writeDraft } from "../lib/draftStash";

export const Route = createFileRoute("/")({
  component: ConversationPage,
});

function ConversationPage() {
  const navigate = useNavigate();
  const { data: models } = useRemote(listModels, [], []);
  const { data: projects } = useRemote(listProjects, [], []);
  const [error, setError] = useState("");
  const [nonce, setNonce] = useState(storedNewThreadNonce);
  const [activeProjectId, setActiveProjectIdState] = useState(getActiveProjectId);
  useEffect(() => {
    const onNewThread = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail;
      if (typeof detail === "string" && detail) setNonce(detail);
      setActiveProjectIdState(getActiveProjectId());
      setError("");
    };
    window.addEventListener(NEW_THREAD_EVENT, onNewThread);
    return () => window.removeEventListener(NEW_THREAD_EVENT, onNewThread);
  }, []);
  const projectName = projects.find((project) => project.id === activeProjectId)?.name;

  const onSend = async ({ text, model, files, agents, skills, command }: SendPayload) => {
    setError("");
    try {
      // Scope the thread to the active project folder (registering a legacy
      // local entry first); never silently fall back to the server's cwd
      // when an active project exists but cannot be registered.
      const location = await activeProjectLocation();
      // No title/agent form: the server generates the title from the
      // first message, and the default agent answers unless @-mentioned.
      const session = await createSession({
        // The picked model carries its reasoning-effort variant; a server
        // rejection throws into the catch below, keeping the draft and
        // never downgrading the variant to make creation pass.
        ...(model ? { model } : {}),
        ...(location ? { location } : {}),
      });
      // A server slash command needs a session to execute on: create it
      // first, then run the command there instead of sending a prompt.
      if (command) {
        try {
          await runSessionCommand(session.id, command.name, command.text, {
            files,
            agents,
            skills,
          });
        } catch (cause) {
          setError(`Could not run /${command.name}: ${errorMessage(cause)}`);
          return false;
        }
        await navigate({ to: "/thread/$id", params: { id: session.id } });
        return true;
      }
      const sent = await sendPrompt(session.id, text, { files, agents, skills });
      if (!sent) {
        // Keep the draft (composer does that on `false`) instead of
        // navigating into an empty thread. A rejected variant is named,
        // not silently retried at a lower effort.
        setError(
          model?.variant
            ? `Could not send with ${model.providerID}/${model.id} at ${model.variant} effort — ` +
                "the server did not accept it, and the effort was not changed for you. " +
                "Your draft is kept; pick another effort or check the connection."
            : "Could not send the message. Check the server connection.",
        );
        return false;
      }
      await navigate({ to: "/thread/$id", params: { id: session.id } });
      return true;
    } catch (cause) {
      setError(`Could not create a thread: ${errorMessage(cause)}`);
      return false;
    }
  };

  return (
    <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
      <div className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-3 py-6 sm:px-6">
        <div className="my-auto flex w-full flex-col items-center gap-8">
          <Hero projectName={projectName} />
          <Composer key={nonce} onSend={onSend} models={models} autoFocus voiceEnabled contextKey={`home-${nonce}`} />
          <div className="flex w-full max-w-[720px] flex-col">
            {[
              `Review the current changes in ${projectName || "this project"} and tell me what needs attention`,
              `Explain how ${projectName || "this project"} is structured, in simple terms`,
              `Plan the next useful task in ${projectName || "this project"} with a short proof first`,
            ].map((suggestion) => (
              <button key={suggestion} type="button" onClick={() => { const next = crypto.randomUUID(); writeDraft(`home-${next}`, suggestion); setNonce(next); }} className="border-b border-border/50 px-2 py-3 text-left text-sm text-muted outline-none transition-colors last:border-0 hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent">
                {suggestion}
              </button>
            ))}
          </div>
          {error && <p role="alert" className="text-sm text-danger">{error}</p>}
          <p className="text-center text-xs text-muted">Agents can make mistakes — verify important results before merging or publishing.</p>
        </div>
      </div>
    </main>
  );
}
