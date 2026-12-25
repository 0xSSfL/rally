import { Link } from "@tanstack/react-router";

import { Icon } from "../components/icons";
import { Badge, Card } from "../components/ui";
import { listAgents } from "../lib/api";
import { useRemote } from "../lib/hooks";

/**
 * Audit W2/W10: there is no "connect an agent" endpoint — agents the server
 * detects are already usable, and the per-thread agent choice happens in the
 * composer (`setSessionAgent`). The old Connect button only set a status
 * string. This page now says so plainly and lists what's actually available;
 * if a real connect/pairing flow lands server-side, wire it here.
 */
export default function ConnectAgentPage() {
  const { data: agents, loading } = useRemote(listAgents, [], []);

  return (
    <main className="min-h-0 flex-1 overflow-y-auto bg-canvas p-6">
      <div className="mx-auto max-w-2xl">
        <h1 className="text-lg font-semibold tracking-tight text-foreground">Agents</h1>
        <p className="mt-1 text-sm text-muted">
          Agents your rally server detects are ready to use — there’s no separate connect
          step. Pick one from the agent menu in the composer when you start a thread.
        </p>
        <Card className="mt-5" title="Available agents">
          {loading && agents.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">Checking agents…</p>
          ) : agents.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">
              No agents detected. Configure a provider on the server, then reload — this
              page can’t add one yet.
            </p>
          ) : (
            <div className="divide-y divide-border">
              {agents.map((agent) => (
                <div key={agent.id} className="flex items-center gap-3 py-3">
                  <Icon name="bot" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">{agent.name ?? agent.id}</span>
                  {agent.description && (
                    <span className="hidden min-w-0 flex-1 truncate text-sm text-muted sm:block">
                      {agent.description}
                    </span>
                  )}
                  <Badge tone="muted">available</Badge>
                </div>
              ))}
            </div>
          )}
        </Card>
        <div className="mt-5 flex gap-2">
          <Link to="/" className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent">Start a thread</Link>
          <Link to="/agents" className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">All agents</Link>
          <Link to="/approve-agent" className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">Approvals</Link>
        </div>
      </div>
    </main>
  );
}
