/**
 * Status chip for one subagent child, shared by the sidebar child rows
 * and the banner on a child thread page. Icon + word, never colour
 * alone. "unknown" renders nothing in compact (sidebar) form — no
 * signal, no label — and an honest "Status unknown" in the banner.
 */
import type { ChildStatus } from "../lib/subagentPanel";
import { childStatusLabel } from "../lib/toolpart";
import { Icon, type IconName } from "./icons";

const PRESENTATION: Record<
  ChildStatus,
  { icon: IconName; className: string; shortLabel?: string }
> = {
  working: { icon: "loader", className: "text-accent" },
  done: { icon: "check", className: "text-emerald-700 dark:text-emerald-400" },
  failed: { icon: "x", className: "text-danger" },
  cancelled: { icon: "circle", className: "text-sidebar-muted-foreground" },
  waiting: { icon: "bell", className: "text-warning", shortLabel: "Waiting" },
  unknown: { icon: "circle", className: "text-sidebar-muted-foreground" },
};

export function SubagentStatusChip({
  status,
  compact = false,
}: {
  status: ChildStatus;
  /** Sidebar rows: shorter waiting label, unknown shows nothing. */
  compact?: boolean;
}) {
  if (compact && status === "unknown") return null;
  const { icon, className, shortLabel } = PRESENTATION[status];
  const label = compact && shortLabel ? shortLabel : childStatusLabel(status);
  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1 text-3xs font-medium ${className}`}
      title={childStatusLabel(status)}
    >
      {status === "working" ? (
        <span className="size-1.5 animate-pulse rounded-full bg-accent" aria-hidden="true" />
      ) : (
        <Icon name={icon} className="size-3" />
      )}
      {label}
    </span>
  );
}
