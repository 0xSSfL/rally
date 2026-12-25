import { Link } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";

import { Icon } from "../components/icons";
import { Button, Card, Row } from "../components/ui";
import { api } from "../lib/api";

interface PairingCode {
  code: string;
  expires_in: number;
}

/**
 * Pairing is real: `POST /api/pair` issues a single-use code (5-minute TTL)
 * that another device exchanges to connect. The previous page invented a
 * random code locally that paired nothing.
 */
export default function PairPage() {
  const [pairing, setPairing] = useState<PairingCode | null>(null);
  const [issuedAt, setIssuedAt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [now, setNow] = useState(() => Date.now());
  const generation = useRef(0);

  const issue = useCallback(async () => {
    const ticket = ++generation.current;
    setLoading(true);
    setError(null);
    try {
      const result = await api<PairingCode>("/pair", { method: "POST" });
      if (ticket !== generation.current) return;
      if (!result?.code) throw new Error("The server did not return a pairing code.");
      setPairing(result);
      setIssuedAt(Date.now());
      setNow(Date.now());
    } catch (cause) {
      if (ticket !== generation.current) return;
      setPairing(null);
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (ticket === generation.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void issue();
  }, [issue]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const remaining = pairing
    ? Math.max(0, Math.ceil((issuedAt + pairing.expires_in * 1000 - now) / 1000))
    : 0;
  const expired = pairing !== null && remaining <= 0;
  const remainingLabel = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, "0")}`;

  return (
    <main className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas p-6">
      <div className="w-full max-w-md">
        <h1 className="text-lg font-semibold tracking-tight text-foreground">Pair a device</h1>
        <p className="mt-1 text-sm text-muted">
          Enter this code in rally on your phone or another computer. It works once, then
          expires.
        </p>
        <Card className="mt-5">
          <div className="py-6 text-center">
            {loading ? (
              <p className="flex items-center justify-center gap-2 text-sm text-muted">
                <Icon name="loader" className="size-4 animate-spin" />
                Asking the server for a code…
              </p>
            ) : error ? (
              <>
                <Icon name="alertTriangle" className="mx-auto size-5 text-danger" />
                <p className="mt-2 text-sm text-foreground">Couldn’t get a pairing code.</p>
                <p className="mt-1 truncate px-4 text-11 text-muted" title={error}>
                  {error}
                </p>
              </>
            ) : pairing ? (
              <>
                <p
                  className={`break-all px-4 font-mono text-lg tracking-wide ${
                    expired ? "text-muted line-through" : "text-accent"
                  }`}
                >
                  {pairing.code}
                </p>
                <p className="mt-3 text-sm tabular-nums text-muted" aria-live="polite">
                  {expired
                    ? "This code has expired — issue a new one."
                    : `Expires in ${remainingLabel}`}
                </p>
              </>
            ) : null}
          </div>
          <div className="border-t border-border">
            <Row label="Single use">
              <span className="text-sm text-foreground">Yes — one device per code</span>
            </Row>
            <Row label="Paired devices">
              <span className="text-sm text-muted">Not reported by this server</span>
            </Row>
          </div>
        </Card>
        <div className="mt-5 flex justify-center gap-2">
          <Button variant="ghost" disabled={loading} onClick={() => void issue()}>
            <Icon name="refresh" className="size-3.5" />
            New code
          </Button>
          <Link
            to="/connect"
            className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground"
          >
            Connection
          </Link>
          <Link
            to="/"
            className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent"
          >
            Done
          </Link>
        </div>
      </div>
    </main>
  );
}
