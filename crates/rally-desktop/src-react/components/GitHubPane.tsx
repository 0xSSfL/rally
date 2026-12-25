/**
 * GitHub panel: branch chip, PR status/checks/comments (read-only via the
 * server's `gh` CLI — rally stores no GitHub tokens), plus Push and
 * Open-PR actions that only run after an explicit confirmation dialog.
 * Nothing here pushes, opens, or refreshes on a timer.
 */
import { useCallback, useEffect, useState } from "react";

import { api, errorMessage } from "../lib/api";
import {
  branchChipLabel,
  checkTone,
  parseGitHubStatus,
  prConfirmText,
  pushConfirmText,
  summarizeChecks,
  type GitHubStatus,
} from "../lib/github";
import { Icon } from "./icons";
import { showLocalToast } from "./Notifications";

type PendingAction = "push" | "pr" | null;

export function GitHubPane({ directory }: { directory?: string }) {
  const [status, setStatus] = useState<GitHubStatus | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [confirming, setConfirming] = useState<PendingAction>(null);
  const [busy, setBusy] = useState<PendingAction>(null);
  const [prTitle, setPrTitle] = useState("");

  const refresh = useCallback(async () => {
    if (!directory) return;
    setLoading(true);
    setError("");
    try {
      const raw = await api<unknown>(
        `/rally/github/status?directory=${encodeURIComponent(directory)}`,
      );
      const parsed = parseGitHubStatus(raw);
      if (!parsed) {
        setError("The server answered with a GitHub status rally could not read.");
        setStatus(null);
      } else {
        setStatus(parsed);
      }
    } catch (cause) {
      setError(errorMessage(cause));
      setStatus(null);
    } finally {
      setLoading(false);
    }
  }, [directory]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const runConfirmed = async (action: "push" | "pr") => {
    if (!directory || busy) return;
    setBusy(action);
    setError("");
    setNotice("");
    try {
      if (action === "push") {
        const result = await api<{ branch: string }>("/rally/github/push", {
          method: "POST",
          body: { directory, confirm: true },
        });
        showLocalToast({ title: "Pushed", body: result.branch });
        setNotice(`Pushed ${result.branch}.`);
      } else {
        const result = await api<{ url: string }>("/rally/github/pr", {
          method: "POST",
          body: { directory, confirm: true, title: prTitle.trim() || undefined },
        });
        showLocalToast({ title: "Pull request opened", body: result.url });
        setNotice(`Pull request opened: ${result.url}`);
        setPrTitle("");
      }
      setConfirming(null);
      await refresh();
    } catch (cause) {
      setError(errorMessage(cause));
      setConfirming(null);
    } finally {
      setBusy(null);
    }
  };

  if (!directory) {
    return (
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        <p className="text-sm text-muted">
          Open a thread in a project folder to see its GitHub status.
        </p>
      </div>
    );
  }

  const pr = status?.pr ?? null;
  const checks = pr ? summarizeChecks(pr.checks) : null;
  const canAct = Boolean(status?.branch && status.ghAvailable && status.repo);

  return (
    <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
      <section className="rounded-lg border border-border bg-surface p-3">
        <div className="flex items-center gap-2">
          <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-accent/20 text-accent">
            <Icon name="pull" className="size-4" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="truncate text-sm font-medium text-foreground">
              {status?.repo?.nameWithOwner ?? "GitHub"}
            </p>
            <p dir="ltr" className="bidi-isolate truncate font-mono text-3xs text-muted" title={directory}>
              {directory}
            </p>
          </div>
          <button
            type="button"
            onClick={() => void refresh()}
            disabled={loading}
            aria-label="Refresh GitHub status"
            title="Refresh GitHub status"
            className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-50"
          >
            <Icon name="refresh" className={`size-4 ${loading ? "animate-spin" : ""}`} />
          </button>
        </div>

        {status && (
          <div className="mt-3 flex flex-wrap items-center gap-1.5">
            <span
              dir="ltr"
              className="bidi-isolate inline-flex items-center gap-1.5 rounded-full border border-border bg-canvas px-2.5 py-1 font-mono text-2xs text-foreground"
              title={status.upstream ? `Upstream: ${status.upstream}` : "No upstream branch yet"}
            >
              <Icon name="branch" className="size-3.5 text-accent" />
              {branchChipLabel(status)}
            </span>
            {status.repo?.defaultBranch && (
              <span className="text-2xs text-muted">
                default branch <span dir="ltr" className="bidi-isolate font-mono">{status.repo.defaultBranch}</span>
              </span>
            )}
          </div>
        )}

        {loading && !status && <p className="mt-3 text-sm text-muted">Reading GitHub status via gh…</p>}
        {error && (
          <p role="alert" className="mt-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger">
            {error}
          </p>
        )}
        {notice && <p className="mt-3 text-sm text-foreground">{notice}</p>}
        {status && !status.ghAvailable && (
          <p className="mt-3 text-sm text-muted">
            {status.ghError ??
              "The GitHub CLI (gh) is not available on the server machine. Rally stores no GitHub tokens — install gh and run `gh auth login` there."}
          </p>
        )}
        {status?.repoError && (
          <p className="mt-3 text-sm text-muted">
            gh could not read a GitHub repository here: {status.repoError}
          </p>
        )}
      </section>

      {status?.repo && (
        <section className="rounded-lg border border-border bg-surface p-3">
          {pr ? (
            <>
              <div className="flex items-start gap-2">
                <div className="min-w-0 flex-1">
                  <p className="text-sm font-medium text-foreground">
                    <span dir="ltr" className="bidi-isolate">#{pr.number}</span> {pr.title}
                  </p>
                  <p className="mt-0.5 text-2xs text-muted">
                    {pr.isDraft ? "Draft · " : ""}
                    {pr.state.toLowerCase()} ·{" "}
                    <span dir="ltr" className="bidi-isolate font-mono">
                      {pr.headRefName} → {pr.baseRefName}
                    </span>
                    {pr.mergeable ? ` · mergeable: ${pr.mergeable.toLowerCase()}` : ""}
                    {pr.reviewDecision ? ` · review: ${pr.reviewDecision.toLowerCase().replaceAll("_", " ")}` : ""}
                  </p>
                </div>
                {pr.url && (
                  <a
                    href={pr.url}
                    target="_blank"
                    rel="noreferrer"
                    className="inline-flex shrink-0 items-center gap-1 rounded-md border border-border bg-canvas px-2 py-1 text-2xs text-foreground outline-none hover:bg-raised"
                  >
                    Open <Icon name="external" className="size-3" />
                  </a>
                )}
              </div>

              <h3 className="mt-3 text-11 font-medium text-muted">
                Checks — {checks?.label}
              </h3>
              {pr.checks.length === 0 ? (
                <p className="mt-1 text-sm text-muted">No checks reported for this PR yet.</p>
              ) : (
                <ul className="mt-1.5 flex flex-col gap-1">
                  {pr.checks.map((check) => {
                    const tone = checkTone(check);
                    return (
                      <li key={check.name} className="flex items-center gap-2 text-sm">
                        <Icon
                          name={tone === "pass" ? "check" : tone === "fail" ? "x" : "clock"}
                          className={`size-3.5 shrink-0 ${
                            tone === "pass" ? "text-accent" : tone === "fail" ? "text-danger" : "text-muted"
                          }`}
                        />
                        <span dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate text-foreground">
                          {check.name}
                        </span>
                        <span className="shrink-0 text-2xs text-muted">
                          {tone === "pending" ? "running" : (check.conclusion ?? check.status).toLowerCase()}
                        </span>
                      </li>
                    );
                  })}
                </ul>
              )}

              <h3 className="mt-3 text-11 font-medium text-muted">
                Comments ({pr.comments.length})
              </h3>
              {pr.comments.length === 0 ? (
                <p className="mt-1 text-sm text-muted">No comments yet.</p>
              ) : (
                <ul className="mt-1.5 flex flex-col gap-2">
                  {pr.comments.map((comment, index) => (
                    <li key={`${comment.author}-${index}`} className="rounded-md border border-border bg-canvas px-2.5 py-2">
                      <p className="text-2xs text-muted">
                        <span dir="ltr" className="bidi-isolate font-medium text-foreground">@{comment.author}</span>
                        {comment.createdAt ? ` · ${comment.createdAt.slice(0, 10)}` : ""}
                      </p>
                      <p className="mt-0.5 whitespace-pre-wrap break-words text-sm text-foreground">
                        {comment.body.length > 600 ? `${comment.body.slice(0, 600)}…` : comment.body}
                      </p>
                    </li>
                  ))}
                </ul>
              )}
            </>
          ) : (
            <>
              <p className="text-sm text-foreground">No pull request for this branch yet.</p>
              {status.prError && <p className="mt-1 text-sm text-muted">{status.prError}</p>}
              <label className="mt-3 block text-11 font-medium text-muted" htmlFor="rally-pr-title">
                PR title (optional — empty uses the branch commits)
              </label>
              <input
                id="rally-pr-title"
                value={prTitle}
                onChange={(event) => setPrTitle(event.currentTarget.value)}
                placeholder="e.g. GUI audit fixes"
                className="mt-1 h-9 w-full rounded-md border border-border bg-canvas px-2.5 text-sm text-foreground outline-none placeholder:text-muted focus:border-primary/70"
              />
            </>
          )}

          <div className="mt-3 flex flex-wrap gap-2 border-t border-border pt-3">
            <button
              type="button"
              disabled={!canAct || busy !== null}
              onClick={() => setConfirming("push")}
              className="h-8 rounded-md border border-border bg-canvas px-3 text-xs font-medium text-foreground outline-none hover:bg-raised disabled:opacity-40"
            >
              Push branch…
            </button>
            {!pr && (
              <button
                type="button"
                disabled={!canAct || busy !== null}
                onClick={() => setConfirming("pr")}
                className="h-8 rounded-md bg-primary px-3 text-xs font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
              >
                Open pull request…
              </button>
            )}
          </div>
          <p className="mt-2 text-2xs text-muted">
            Push and PR creation never run automatically — each asks first, here.
          </p>

          {confirming && status && (
            <div
              role="alertdialog"
              aria-label={confirming === "push" ? "Confirm push" : "Confirm pull request"}
              className="mt-3 rounded-md border border-border bg-canvas p-3"
            >
              <p className="text-sm text-foreground">
                {confirming === "push" ? pushConfirmText(status) : prConfirmText(status, prTitle)}
              </p>
              <div className="mt-2.5 flex gap-2">
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => void runConfirmed(confirming)}
                  className="h-8 rounded-md bg-primary px-3 text-xs font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
                >
                  {busy === confirming
                    ? confirming === "push"
                      ? "Pushing…"
                      : "Opening…"
                    : confirming === "push"
                      ? "Yes, push"
                      : "Yes, open PR"}
                </button>
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => setConfirming(null)}
                  className="h-8 rounded-md border border-border px-3 text-xs text-muted outline-none hover:text-foreground disabled:opacity-40"
                >
                  Cancel
                </button>
              </div>
            </div>
          )}
        </section>
      )}
    </div>
  );
}
