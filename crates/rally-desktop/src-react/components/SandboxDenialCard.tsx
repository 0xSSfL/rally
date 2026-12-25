/**
 * Sandbox network-denial cards, mounted once in the shell so a blocked
 * connection surfaces wherever the user is — after the turn, not as a
 * blocking modal. Polls `GET /api/rally/sandbox/denials` every 5s and
 * shows only pending denials; poll failures stay silent (an older
 * server without the endpoint must not spam the UI), while action
 * failures are shown on the card. After an action the card reports
 * exactly what the server answered — including the retry shell id or
 * the retry error — and stays until dismissed.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import { errorMessage } from "../lib/api";
import {
  denialTitle,
  getSandboxDenials,
  pendingDenials,
  resolveSandboxDenial,
  truncateCommand,
  type DenialAction,
  type DenialResolution,
  type SandboxDenial,
} from "../lib/sandbox";
import { Icon } from "./icons";
import { Button } from "./ui";

const POLL_MS = 5000;

interface ResolvedCard {
  id: string;
  title: string;
  message: string;
  failed: boolean;
}

function resolutionMessage(action: DenialAction, result: DenialResolution): string {
  const base =
    action === "allow_once"
      ? "Allowed once."
      : action === "always"
        ? "Always allowed — added to the allowlist."
        : "Denied. The command was not retried.";
  if (action === "deny") return base;
  if (result.retryError) return `${base} Retry failed: ${result.retryError}`;
  if (result.retryShellId) return `${base} Command retried (shell ${result.retryShellId}).`;
  return `${base} The server did not report a retry — re-run the command if it is still needed.`;
}

export function SandboxDenialCard() {
  const [denials, setDenials] = useState<SandboxDenial[]>([]);
  const [resolved, setResolved] = useState<ResolvedCard[]>([]);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});
  /** Ids already acted on, so a lagging poll cannot resurrect them. */
  const actedRef = useRef<Set<string>>(new Set());

  const poll = useCallback(async () => {
    try {
      const next = pendingDenials(await getSandboxDenials()).filter(
        (denial) => !actedRef.current.has(denial.id),
      );
      setDenials(next);
    } catch {
      // Silent: no endpoint / server down shows nothing rather than an
      // error card for a feature that may not exist on this server.
    }
  }, []);

  useEffect(() => {
    void poll();
    const timer = window.setInterval(() => void poll(), POLL_MS);
    return () => window.clearInterval(timer);
  }, [poll]);

  async function act(denial: SandboxDenial, action: DenialAction) {
    if (busyId) return;
    setBusyId(denial.id);
    setErrors((current) => ({ ...current, [denial.id]: "" }));
    try {
      const result = await resolveSandboxDenial(denial.id, action, action !== "deny");
      actedRef.current.add(denial.id);
      setDenials((current) => current.filter((item) => item.id !== denial.id));
      setResolved((current) => [
        ...current.filter((card) => card.id !== denial.id),
        {
          id: denial.id,
          title: denialTitle(denial),
          message: resolutionMessage(action, result),
          failed: Boolean(result.retryError),
        },
      ]);
    } catch (cause) {
      setErrors((current) => ({
        ...current,
        [denial.id]: `Could not send that decision: ${errorMessage(cause)}`,
      }));
    } finally {
      setBusyId(null);
    }
  }

  if (denials.length === 0 && resolved.length === 0) return null;

  return (
    <div className="pointer-events-none fixed bottom-4 right-4 z-50 flex w-[min(24rem,calc(100vw-2rem))] flex-col gap-2">
      {denials.map((denial) => (
        <section
          key={denial.id}
          role="alert"
          aria-label={denialTitle(denial)}
          className="pointer-events-auto rounded-xl border border-warning/40 bg-raised p-3 shadow-xl"
        >
          <p className="flex items-start gap-2 text-sm font-medium text-foreground">
            <Icon name="shield" className="mt-0.5 size-4 shrink-0 text-warning" />
            <span className="min-w-0 break-words">{denialTitle(denial)}</span>
          </p>
          {denial.command && (
            <p
              title={denial.command}
              className="mt-1.5 truncate rounded-md bg-canvas px-2 py-1 font-mono text-xs text-muted"
            >
              {truncateCommand(denial.command)}
            </p>
          )}
          {(denial.workspace || denial.cwd) && (
            <p className="mt-1.5 truncate text-xs text-muted" title={denial.workspace || denial.cwd}>
              Workspace: {denial.workspace || denial.cwd}
            </p>
          )}
          {denial.sessionId && (
            <p className="mt-0.5 text-xs leading-relaxed text-muted" title={denial.sessionId}>
              Session: <span className="break-all font-mono">{denial.sessionId}</span> — this
              session's own sandbox; approval is scoped to this session and host.
            </p>
          )}
          <div className="mt-2.5 flex flex-wrap gap-1.5">
            <Button
              size="xs"
              variant="primary"
              disabled={busyId !== null}
              onClick={() => void act(denial, "allow_once")}
            >
              Allow once + retry
            </Button>
            <Button
              size="xs"
              variant="secondary"
              disabled={busyId !== null}
              onClick={() => void act(denial, "always")}
            >
              Always allow + retry
            </Button>
            <Button
              size="xs"
              variant="ghost"
              disabled={busyId !== null}
              onClick={() => void act(denial, "deny")}
            >
              Deny
            </Button>
          </div>
          {busyId === denial.id && (
            <p role="status" className="mt-2 text-xs text-muted">
              Sending decision…
            </p>
          )}
          {errors[denial.id] && (
            <p role="alert" className="mt-2 text-xs text-danger">
              {errors[denial.id]}
            </p>
          )}
        </section>
      ))}
      {resolved.map((card) => (
        <section
          key={card.id}
          role="status"
          aria-label={card.title}
          className={`pointer-events-auto rounded-xl border bg-raised p-3 shadow-xl ${
            card.failed ? "border-danger/40" : "border-border"
          }`}
        >
          <div className="flex items-start gap-2">
            <Icon
              name={card.failed ? "alertTriangle" : "check"}
              className={`mt-0.5 size-4 shrink-0 ${card.failed ? "text-danger" : "text-accent"}`}
            />
            <div className="min-w-0 flex-1">
              <p className="break-words text-sm font-medium text-foreground">{card.title}</p>
              <p className={`mt-0.5 text-sm ${card.failed ? "text-danger" : "text-muted"}`}>
                {card.message}
              </p>
            </div>
            <button
              type="button"
              aria-label="Dismiss"
              title="Dismiss"
              onClick={() =>
                setResolved((current) => current.filter((item) => item.id !== card.id))
              }
              className="grid size-6 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="x" className="size-3.5" />
            </button>
          </div>
        </section>
      ))}
    </div>
  );
}
