/**
 * Thread-header sandbox badge. Renders only when the server reports the
 * sandbox enabled: a shield "Sandboxed" when bubblewrap is available,
 * a danger "Sandbox unavailable" warning when it is not (commands fail
 * closed). Off / unknown / load failure render nothing — never imply
 * protection that is not confirmed. Refetches on mount and follows
 * Settings toggles via `SANDBOX_CHANGED_EVENT`.
 */
import { useEffect, useState } from "react";

import {
  getSandboxState,
  SANDBOX_CHANGED_EVENT,
  sandboxBadge,
  type SandboxState,
} from "../lib/sandbox";
import { Icon } from "./icons";

export function SandboxBadge() {
  const [state, setState] = useState<SandboxState | null>(null);

  useEffect(() => {
    let cancelled = false;
    getSandboxState()
      .then((next) => {
        if (!cancelled) setState(next);
      })
      .catch(() => {
        if (!cancelled) setState(null);
      });
    const onChanged = (event: Event) => {
      const detail = (event as CustomEvent<SandboxState>).detail;
      if (detail) setState(detail);
    };
    window.addEventListener(SANDBOX_CHANGED_EVENT, onChanged);
    return () => {
      cancelled = true;
      window.removeEventListener(SANDBOX_CHANGED_EVENT, onChanged);
    };
  }, []);

  const badge = sandboxBadge(state);
  if (!badge) return null;

  return (
    <span
      role="status"
      aria-label={badge.label}
      title={badge.title}
      className={`flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border px-1.5 py-0.5 text-11 font-medium ${
        badge.kind === "sandboxed"
          ? "border-accent/40 bg-accent/10 text-accent"
          : "border-danger/40 bg-danger/10 text-danger"
      }`}
    >
      <Icon
        name={badge.kind === "sandboxed" ? "shield" : "alertTriangle"}
        className="size-3"
      />
      {badge.kind === "sandboxed" ? <span className="sr-only">{badge.label}</span> : badge.label}
    </span>
  );
}
