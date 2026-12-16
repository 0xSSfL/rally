import { Badge, Card, Page, Row } from "../components/ui";
import { displayServerUrl } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ApproveAgentPage() {
  const { data: url } = useRemote(displayServerUrl, "—", []);
  return (
    <Page eyebrow="Agents" title="Approve agent" description="Review requests from agents on other machines.">
      <Card title="Pending requests">
        <Row label="Requests"><Badge tone="muted">none</Badge></Row>
      </Card>
      <Card title="This machine">
        <Row label="Server"><span className="font-mono text-xs text-muted">{url}</span></Row>
      </Card>
    </Page>
  );
}
