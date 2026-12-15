import { Link } from "@tanstack/react-router";

import { Badge, Button, Card, Row } from "../components/ui";
import { displayServerUrl, getInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ConnectPage() {
  const { data: info, loading } = useRemote(getInfo, {}, []);
  const { data: serverUrl } = useRemote(displayServerUrl, "—", []);

  return (
    <main className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas p-6">
      <div className="w-full max-w-md">
        <div className="mb-6 text-center">
          <span className="mx-auto grid size-10 place-items-center rounded-xl bg-accent text-lg font-bold text-onaccent">r</span>
          <h1 className="mt-3 text-lg font-semibold tracking-tight text-foreground">Connect to rally</h1>
          <p className="mt-1 text-sm text-muted">This client attaches to a local or remote rally server.</p>
        </div>
        <Card title="Server">
          <Row label="Address"><code className="text-11 text-muted">{serverUrl}</code></Row>
          <Row label="Status">
            {loading ? <Badge tone="muted">checking</Badge> : <Badge tone="accent">{info.version ? "connected" : "unavailable"}</Badge>}
          </Row>
          <Row label="Version"><span className="text-sm text-foreground">{info.version ?? "—"}</span></Row>
        </Card>
        <div className="mt-5 flex flex-wrap items-center justify-center gap-2">
          <Button variant="ghost" onClick={() => window.location.reload()}>Reconnect</Button>
          <Link to="/pair" className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent">Pair a device</Link>
          <Link to="/" className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">Open rally</Link>
        </div>
      </div>
    </main>
  );
}
