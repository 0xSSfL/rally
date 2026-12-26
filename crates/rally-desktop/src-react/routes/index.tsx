import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useState } from "react";

import { Composer, Hero, type SendPayload } from "../components/chat";
import {
  activeProjectLocation,
  createSession,
  errorMessage,
  listModels,
  runSessionCommand,
  sendPrompt,
} from "../lib/api";
import { useRemote } from "../lib/hooks";

export const Route = createFileRoute("/")({
  component: ConversationPage,
});

function ConversationPage() {
  const navigate = useNavigate();
  const { data: models } = useRemote(listModels, [], []);
  const [error, setError] = useState("");

  const onSend = async ({ text, model, files, agents, skills, command }: SendPayload) => {
    setError("");
    try {
      // Scope the thread to the active project folder (registering a legacy
      // local entry first); never silently fall back to the server's cwd
      // when an active project exists but cannot be registered.
      const location = await activeProjectLocation();
      const titleSource = text || files[0]?.name || "New thread";
      const session = await createSession({
        title: titleSource.length > 48 ? `${titleSource.slice(0, 48)}…` : titleSource,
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
          <Hero />
          <Composer onSend={onSend} models={models} autoFocus voiceEnabled contextKey="home" />
          {error && <p role="alert" className="text-sm text-danger">{error}</p>}
        </div>
      </div>
    </main>
  );
}
