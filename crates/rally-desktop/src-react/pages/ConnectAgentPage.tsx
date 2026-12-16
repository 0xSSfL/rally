import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { Icon } from "../components/icons";
import { Badge, Button, Card } from "../components/ui";
import { listAgents } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ConnectAgentPage() {
  const { data: agents, loading } = useRemote(listAgents, [], []);
  const [status, setStatus] = useState("");

  return (
    <main className="min-h-0 flex-1 overflow-y-auto bg-canvas p-6">
      <div className="mx-auto max-w-2xl">
        <h1 className="text-lg font-semibold tracking-tight text-foreground">Connect an agent</h1>
        <p className="mt-1 text-sm text-muted">Agents already detected by the server can be connected here.</p>
        <Card className="mt-5" title="Available agents">
          {loading && agents.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">Checking agents…</p>
          ) : agents.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">No agents detected.</p>
          ) : (
            <div className="divide-y divide-border">
              {agents.map((agent) => (
                <div key={agent.id} className="flex items-center gap-3 py-3">
                  <Icon name="bot" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">{agent.name ?? agent.id}</span>
                  <Badge tone="muted">detected</Badge>
                  <Button size="xs" variant="outline" onClick={() => setStatus(`Connecting ${agent.name ?? agent.id}…`)}>Connect</Button>
                </div>
              ))}
            </div>
          )}
        </Card>
        {status && <p className="mt-3 text-sm text-muted">{status}</p>}
        <div className="mt-5 flex gap-2">
          <Link to="/agents" className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">All agents</Link>
          <Link to="/approve-agent" className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent">Approvals</Link>
        </div>
      </div>
    </main>
  );
}
