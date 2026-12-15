import { Link } from "@tanstack/react-router";

import { Badge, Card, Page, Row } from "../components/ui";
import { displayServerUrl, getInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function AboutPage() {
  const { data: info } = useRemote(getInfo, {}, []);
  const { data: serverUrl } = useRemote(displayServerUrl, "—", []);

  return (
    <Page eyebrow="Rally" title="About" description="Build and connection information.">
      <div className="mx-auto max-w-2xl space-y-5">
        <div className="rounded-xl border border-border bg-surface p-6 text-center">
          <span className="mx-auto grid size-12 place-items-center rounded-xl bg-accent text-xl font-bold text-onaccent">r</span>
          <h2 className="mt-3 text-lg font-semibold tracking-tight text-foreground">rally.</h2>
          <p className="mt-1 text-sm text-muted">One fast TUI and GUI for all your coding agents.</p>
        </div>
        <Card title="Connection">
          <Row label="Server"><code className="text-11 text-muted">{serverUrl}</code></Row>
          <Row label="Version"><Badge tone="muted">{info.version ?? "unknown"}</Badge></Row>
          <Row label="Hostname"><span className="text-sm text-foreground">{info.hostname ?? "—"}</span></Row>
        </Card>
        <Card title="Links">
          <Row label="Settings"><Link to="/settings/$section" params={{ section: "about" }} className="text-sm text-accent hover:underline">About settings</Link></Row>
          <Row label="Connect"><Link to="/connect" className="text-sm text-accent hover:underline">Connect to a server</Link></Row>
        </Card>
      </div>
    </Page>
  );
}
