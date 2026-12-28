import { Link } from "@tanstack/react-router";

import { RallyLogo } from "../components/icons";
import { Badge, Card, Page, Row } from "../components/ui";
import { displayServerUrl, getInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";
import { assessService, GUI_BUILD, GUI_VERSION } from "../lib/serviceVersion";

export default function AboutPage() {
  const { data: info } = useRemote(getInfo, {}, []);
  const { data: serverUrl } = useRemote(displayServerUrl, "—", []);

  return (
    <Page eyebrow="Rally" title="About" description="Build and connection information.">
      <div className="mx-auto flex max-w-2xl flex-col gap-6">
        <div className="rounded-xl border border-border bg-surface p-6 text-center">
          <RallyLogo className="mx-auto size-12" />
          <h2 className="mt-3 text-lg font-semibold tracking-tight text-foreground">rally.</h2>
          <p className="mt-1 text-sm text-muted">One fast TUI and GUI for all your coding agents.</p>
        </div>
        <Card title="Connection">
          <Row label="Server"><code className="truncate font-mono text-11 text-muted">{serverUrl}</code></Row>
          <Row label="GUI build"><Badge tone="muted">{GUI_BUILD ?? GUI_VERSION}</Badge></Row>
          <Row label="Service build">
            <Badge tone="muted">{info.rally?.build ?? "unknown (old service)"}</Badge>
          </Row>
          <Row label="Service version"><Badge tone="muted">{info.version ?? "unknown"}</Badge></Row>
          <Row label="Service status">
            <span className="text-sm text-foreground">
              {assessService(info).status === "ok"
                ? "Up to date for this GUI"
                : assessService(info).status === "mismatch"
                  ? "Out of date — run `rally upgrade`"
                  : "Unknown"}
            </span>
          </Row>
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
