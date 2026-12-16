import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { Button, Card, Row } from "../components/ui";

export default function PairPage() {
  const [code] = useState(() => Math.random().toString(36).slice(2, 8).toUpperCase());
  const [status, setStatus] = useState("Waiting for a device…");

  return (
    <main className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas p-6">
      <div className="w-full max-w-md">
        <h1 className="text-lg font-semibold tracking-tight text-foreground">Pair a device</h1>
        <p className="mt-1 text-sm text-muted">Enter this code in the rally app on your phone or another computer.</p>
        <Card className="mt-5">
          <div className="py-6 text-center">
            <p className="font-mono text-2xl tracking-[0.3em] text-accent">{code}</p>
            <p className="mt-3 text-sm text-muted">{status}</p>
          </div>
          <div className="border-t border-border">
            <Row label="Expires in"><span className="text-sm text-foreground">10 minutes</span></Row>
            <Row label="Devices"><span className="text-sm text-foreground">0 paired</span></Row>
          </div>
        </Card>
        <div className="mt-5 flex justify-center gap-2">
          <Button variant="ghost" onClick={() => setStatus("A new code has been issued.")}>New code</Button>
          <Link to="/settings/$section" params={{ section: "devices" }} className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">Device settings</Link>
          <Link to="/" className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent">Done</Link>
        </div>
      </div>
    </main>
  );
}
