import { Link } from "@tanstack/react-router";

import { Icon } from "../components/icons";
import { Badge, EmptyState, Page } from "../components/ui";
import { listAgents } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function AgentsPage() {
  const { data: agents, loading } = useRemote(listAgents, [], []);

  return (
    <Page
      eyebrow="Catalog"
      title="Agents"
      description="Coding agents available to rally."
      actions={<Link to="/connect-agent" className="text-sm text-accent hover:underline">Connect an agent</Link>}
    >
      {loading && agents.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Checking agents…</p>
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
            <div key={agent.id} className="rounded-lg border border-border bg-surface p-4">
              <div className="flex items-center gap-3">
                <span className="grid size-9 place-items-center rounded-lg bg-accent/15 text-accent">
                  <Icon name="bot" className="size-4" />
                </span>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium text-foreground">{agent.name ?? agent.id}</p>
                  <p className="truncate text-xs text-muted">{agent.description ?? agent.id}</p>
                </div>
                <Badge tone="muted">ready</Badge>
              </div>
              {agent.model && (
                <p className="mt-3 truncate border-t border-border pt-2 text-11 text-muted">
                  Model: {agent.model.id}
                </p>
              )}
            </div>
          ))}
        </div>
      )}
    </Page>
  );
}
