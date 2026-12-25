import { Link } from "@tanstack/react-router";

import { Badge, Card, EmptyState, Page, Row } from "../components/ui";
import { listBranches, listSessions } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function PullRequestsPage() {
  const { data: branches } = useRemote(listBranches, [], []);
  const { data: sessions } = useRemote(listSessions, [], []);

  return (
    <Page
      eyebrow="Source control"
      title="Pull requests"
      description="Local branches and recent threads. Pull-request hosting integration isn’t available in this GUI yet."
      actions={<Link to="/issues" className="text-sm text-accent hover:underline">Issues</Link>}
    >
      <div className="mx-auto max-w-3xl space-y-5">
        <Card title="Branches" description="Local branches reported by the server.">
          {branches.length === 0 ? (
            <EmptyState
              icon="branch"
              title="No branches reported"
              description="No repository branches were reported by the server."
              action={<Link to="/projects" className="text-sm text-accent hover:underline">Open a project</Link>}
            />
          ) : (
            <div className="divide-y divide-border">
              {branches.map((branch, index) => (
                <Row key={`${String(branch.name)}-${index}`} label={String(branch.name ?? "branch")} hint={branch.current ? "current" : undefined}>
                  {Boolean(branch.current) && <Badge tone="accent">current</Badge>}
                </Row>
              ))}
            </div>
          )}
        </Card>
        <Card title="Related threads">
          {sessions.length === 0 ? (
            <p className="py-4 text-center text-sm text-muted">No threads yet.</p>
          ) : (
            <div className="divide-y divide-border">
              {sessions.slice(0, 5).map((session) => (
                <Link key={session.id} to="/thread/$id" params={{ id: session.id }} title={session.title ?? "Untitled thread"} className="block truncate py-2 text-sm text-foreground hover:text-accent">
                  {session.title ?? "Untitled thread"}
                </Link>
              ))}
            </div>
          )}
        </Card>
      </div>
    </Page>
  );
}
