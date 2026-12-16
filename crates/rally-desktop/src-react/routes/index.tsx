import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useState } from "react";

import { Composer, Hero, type SendPayload } from "../components/chat";
import { createSession, listModels, sendPrompt } from "../lib/api";
import { useRemote } from "../lib/hooks";

export const Route = createFileRoute("/")({
  component: ConversationPage,
});

function ConversationPage() {
  const navigate = useNavigate();
  const { data: models } = useRemote(listModels, [], []);
  const [error, setError] = useState("");

  const onSend = async ({ text, model }: SendPayload) => {
    setError("");
    const session = await createSession({
      title: text.length > 48 ? `${text.slice(0, 48)}…` : text,
      ...(model ? { model } : {}),
    });
    if (!session) {
      setError("Could not create a thread. Check that the rally server is running.");
      return;
    }
    await sendPrompt(session.id, text);
    await navigate({ to: "/thread/$id", params: { id: session.id } });
  };

  return (
    <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-8 px-6">
        <Hero />
        <Composer onSend={onSend} models={models} autoFocus />
        {error && <p className="text-sm text-muted">{error}</p>}
      </div>
    </main>
  );
}
