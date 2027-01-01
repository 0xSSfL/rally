/**
 * Settings → Permissions: trusted workspaces, with revoke.
 *
 * Trust approves one exact set of executable project definitions per
 * workspace (fingerprint-bound; editing them re-prompts). Revoking
 * here holds them again on next load and the trust modal returns when
 * the workspace is opened. Error and empty are distinct states: a
 * failed list never renders as "nothing trusted".
 */
import { useCallback, useEffect, useState } from "react";

import {
  listTrustedWorkspaces,
  revokeWorkspaceTrust,
  type WorkspaceTrustListEntry,
} from "../../lib/workspaceTrust";
import { Button, Card } from "../ui";

export function WorkspaceTrustSettings() {
  const [entries, setEntries] = useState<WorkspaceTrustListEntry[] | null>(
    null,
  );
  const [error, setError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      setEntries(await listTrustedWorkspaces());
    } catch (cause) {
      setEntries(null);
      setError(
        cause instanceof Error
          ? cause.message
          : "Trusted workspaces could not be loaded.",
      );
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const revoke = async (entry: WorkspaceTrustListEntry) => {
    if (revoking) return;
    setRevoking(entry.directory);
    setError(null);
    try {
      await revokeWorkspaceTrust(entry.directory);
      await load();
    } catch (cause) {
      setError(
        cause instanceof Error
          ? cause.message
          : "Trust could not be revoked.",
      );
    } finally {
      setRevoking(null);
    }
  };

  return (
    <Card title="Trusted workspaces">
      <p className="text-sm leading-relaxed text-muted">
        A trusted workspace may run the MCP servers, plugins, skills and
        permission rules from its own project configuration. Approval covers
        one exact configuration — editing it asks again. Revoking holds it
        back immediately for new threads.
      </p>
      {error && (
        <div role="alert" className="mt-3 flex flex-wrap items-center gap-2">
          <p className="min-w-0 flex-1 text-sm text-danger">{error}</p>
          <Button variant="secondary" onClick={() => void load()}>
            Retry
          </Button>
        </div>
      )}
      {entries === null && !error && (
        <p className="mt-3 text-sm text-muted" aria-busy="true">
          Loading trusted workspaces…
        </p>
      )}
      {entries !== null && entries.length === 0 && (
        <p className="mt-3 text-sm text-muted">
          No workspace is trusted. Project configuration stays held back
          until you approve it when opening a workspace.
        </p>
      )}
      {entries !== null && entries.length > 0 && (
        <ul className="mt-3 flex flex-col divide-y divide-border">
          {entries.map((entry) => (
            <li
              key={entry.directory}
              className="flex flex-wrap items-center gap-3 py-2"
            >
              <div className="min-w-0 flex-1">
                <p
                  dir="auto"
                  className="break-all text-start text-sm text-foreground"
                >
                  {entry.workspace}
                </p>
                <p className="text-xs text-muted">
                  Approved configuration {entry.fingerprintPrefix}…
                </p>
              </div>
              <Button
                variant="secondary"
                disabled={revoking !== null}
                onClick={() => void revoke(entry)}
              >
                {revoking === entry.directory ? "Revoking…" : "Revoke"}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
