import { Link } from "@tanstack/react-router";

import { Icon } from "../components/icons";
import { Badge, Card, EmptyState, Page } from "../components/ui";
import { listMcp } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function McpPage() {
  const { data: servers, loading } = useRemote(listMcp, [], []);

  return (
    <Page
      eyebrow="Tools"
      title="MCP"
      description="Model Context Protocol servers connected to rally."
      actions={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Manage servers</Link>}
    >
      <div className="mx-auto max-w-3xl">
        <Card title="Servers">
          {loading && servers.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">Checking servers…</p>
          ) : servers.length === 0 ? (
            <EmptyState
              icon="plug"
              title="No MCP servers"
              description="Connect an MCP server to expose additional tools to your agents."
            />
          ) : (
            <div className="divide-y divide-border">
              {servers.map((server, index) => (
                <div key={`${server.name}-${index}`} className="flex items-center gap-3 py-2">
                  <Icon name="plug" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">{server.name}</span>
                  <Badge tone="muted">{server.status ?? "connected"}</Badge>
                </div>
              ))}
            </div>
          )}
        </Card>
      </div>
    </Page>
  );
}
