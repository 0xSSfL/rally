import { Link } from "@tanstack/react-router";

import { Badge, Card, EmptyState, Page, Row } from "../components/ui";
import { getVcsStatus } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function IssuesPage() {
  const { data: files, loading } = useRemote(getVcsStatus, [], []);

  return (
    <Page
      eyebrow="Source control"
      title="Issues"
      description="Local working-tree changes. Issue-tracker integration isn’t available in this GUI yet."
      actions={<Link to="/pull-requests" className="text-sm text-accent hover:underline">Pull requests</Link>}
    >
      <div className="mx-auto max-w-3xl space-y-5">
        <Card title="Working tree" description="Files with local changes that may relate to an issue.">
          {loading && files.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">Checking repository…</p>
          ) : files.length === 0 ? (
            <EmptyState
              icon="info"
              title="No local changes"
              description="The working tree is clean, or no repository is open. Open a thread to start work."
              action={<Link to="/" className="text-sm text-accent hover:underline">Back to threads</Link>}
            />
          ) : (
            <div className="divide-y divide-border">
              {files.slice(0, 12).map((file, index) => (
                <Row key={`${String(file.file)}-${index}`} label={String(file.file)} hint={String(file.status ?? "modified")}>
                  <Badge tone="muted">{String(file.status ?? "M")}</Badge>
                </Row>
              ))}
            </div>
          )}
        </Card>
      </div>
    </Page>
  );
}
