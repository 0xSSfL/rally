/**
 * Non-silent warning when the attached background service is older than
 * this GUI (see lib/serviceVersion.ts). The GUI attaches to whatever
 * service is already running; an old one silently lacks current
 * browser/metrics behaviour, so the mismatch is named with the exact
 * update command. The GUI never kills or restarts the service itself —
 * `rally upgrade` restarts it on the new binary, preserving sessions
 * and data. The banner clears itself once the service reports a
 * current handshake (polled, so running the command is enough).
 */
import { useEffect, useState } from "react";

import { getInfo } from "../lib/api";
import { copyText } from "../lib/clipboard";
import { assessService, GUI_BUILD, GUI_VERSION, type ServiceAssessment } from "../lib/serviceVersion";

export function ServiceVersionBanner() {
  const [assessment, setAssessment] = useState<ServiceAssessment>({ status: "unknown" });
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const check = () => {
      void getInfo().then((info) => {
        if (!cancelled) setAssessment(assessService(info));
      });
    };
    check();
    const timer = window.setInterval(check, 30_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  if (assessment.status !== "mismatch") return null;

  const copyCommand = () => {
    void copyText(assessment.updateCommand).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div
      role="alert"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-warning/40 bg-warning/10 px-4 py-2 text-sm text-foreground"
    >
      <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-warning" />
      <span className="min-w-0 flex-1">
        <span className="font-medium">Background service is out of date.</span>{" "}
        {assessment.reasons.join(" ")}{" "}
        <span className="text-muted">
          GUI {GUI_BUILD ?? GUI_VERSION}
          {assessment.serviceBuild
            ? ` · service ${assessment.serviceBuild}`
            : assessment.serviceVersion
              ? ` · service reports upstream ${assessment.serviceVersion} with no rally build`
              : ""}
          . Run{" "}
        </span>
        <code className="rounded bg-surface px-1.5 py-0.5 font-mono text-xs">
          {assessment.updateCommand}
        </code>
        <span className="text-muted">
          {" "}
          — it restarts the service on the new version and keeps your sessions and data. If the
          binary is already updated, run{" "}
        </span>
        <code className="rounded bg-surface px-1.5 py-0.5 font-mono text-xs">
          {assessment.restartCommand}
        </code>
        <span className="text-muted"> instead. This banner clears once the service is current.</span>
      </span>
      <button
        type="button"
        onClick={copyCommand}
        className="shrink-0 rounded-md border border-warning/40 bg-surface px-3 py-1 text-sm text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent"
      >
        {copied ? "Copied" : "Copy update command"}
      </button>
    </div>
  );
}
