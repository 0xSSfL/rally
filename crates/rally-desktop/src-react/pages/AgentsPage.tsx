import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";

import { Icon } from "../components/icons";
import { Button, EmptyState, Page } from "../components/ui";
import { activeProjectLocation, createSession, errorMessage, listAgents, type AgentInfo } from "../lib/api";
import { providerDisplayName } from "../lib/format";
import { useConnection, useRemote } from "../lib/hooks";

export default function AgentsPage() {
  const navigate = useNavigate();
  const { data: agents, loading } = useRemote(listAgents, [], []);
  const connection = useConnection();
  const [startingId, setStartingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Same session-creation path as the New task dialog, with the agent chosen
  // and the thread scoped to the active project: create, then open it.
  // Failures carry the server's message instead of navigating nowhere.
  const startChat = async (agent: AgentInfo) => {
    if (startingId) return;
    setError(null);
    setStartingId(agent.id);
    try {
      const location = await activeProjectLocation();
      const session = await createSession({
        agent: agent.id,
        ...(location ? { location } : {}),
      });
      await navigate({ to: "/thread/$id", params: { id: session.id } });
    } catch (cause) {
      setError(
        `Could not start a thread with ${agent.name ?? agent.id}: ${errorMessage(cause)}`,
      );
    } finally {
      setStartingId(null);
    }
  };

  return (
    <Page
      title="Agents"
      description="Coding agents available to rally."
      actions={<Link to="/connect-agent" className="text-sm text-accent hover:underline">Connect an agent</Link>}
    >
      {error && (
        <p role="alert" className="mx-auto mb-3 max-w-4xl text-sm text-danger">
          {error}
        </p>
      )}
      {loading && agents.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Checking agents…</p>
      ) : connection.status === "offline" && agents.length === 0 ? (
        <EmptyState
          icon="bot"
          title="Can't reach the rally server"
          description="Your agents are not gone — the server did not answer. Use Retry in the banner above once it is running again."
        />
      ) : agents.length === 0 ? (
        <EmptyState
          icon="bot"
          title="No agents detected"
          description="Start a provider in settings to see it here."
          action={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Set up a provider</Link>}
        />
      ) : (
        <div className="mx-auto grid max-w-4xl gap-3 sm:grid-cols-2">
          {agents.map((agent) => (
            <div key={agent.id} className="flex flex-col rounded-lg border border-border bg-surface p-4">
              <div className="flex items-center gap-3">
                <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent/15 text-accent">
                  <Icon name="bot" className="size-4" />
                </span>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium text-foreground" title={agent.name ?? agent.id}>{agent.name ?? agent.id}</p>
                  {agent.name && agent.name !== agent.id && (
                    <p className="truncate font-mono text-11 text-muted" title={agent.id}>{agent.id}</p>
                  )}
                </div>
              </div>
              <p className="mt-3 flex-1 text-sm text-muted">
                {agent.description?.trim() || "No description provided by the server."}
              </p>
              <div className="mt-3 flex items-center justify-between gap-3 border-t border-border pt-3">
                <p className="min-w-0 truncate text-11 text-muted" title={agent.model?.id}>
                  {agent.model
                    ? `${providerDisplayName(agent.model.providerID)} · ${agent.model.id}`
                    : "No model pinned — uses the thread default"}
                </p>
                <Button
                  size="xs"
                  variant="secondary"
                  disabled={startingId !== null}
                  onClick={() => void startChat(agent)}
                >
                  <Icon name="chat" className="size-3.5" />
                  {startingId === agent.id ? "Starting…" : "Start thread"}
                </Button>
              </div>
            </div>
          ))}
        </div>
      )}
    </Page>
  );
}
