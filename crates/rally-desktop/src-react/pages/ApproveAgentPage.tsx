import { Badge, Card, Page, Row } from "../components/ui";
import { displayServerUrl } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ApproveAgentPage() {
  const { data: url } = useRemote(displayServerUrl, "—", []);
  return (
    <Page eyebrow="Agents" title="Approve agent" description="Agent approval requests from other machines.">
      <Card title="Pending requests" description="This server doesn’t expose an approval queue to the GUI, so pending requests can’t be shown or acted on here yet.">
        <Row label="Requests"><Badge tone="muted">unknown</Badge></Row>
      </Card>
      <Card title="This machine">
        <Row label="Server"><span className="font-mono text-xs text-muted">{url}</span></Row>
      </Card>
    </Page>
  );
}
