/**
 * GitHub panel data shapes + pure presentation logic.
 *
 * The server (`GET /api/rally/github/status`) shells the user's own `gh` CLI
 * in the project directory — rally stores no GitHub tokens. Push and
 * open-PR are separate confirm-gated POSTs the panel only sends after the
 * user clicks through an explicit confirmation; nothing here auto-runs.
 */

export interface GitHubCheck {
  readonly name: string;
  readonly status: string;
  readonly conclusion: string | null;
  readonly url: string | null;
}

export interface GitHubComment {
  readonly author: string;
  readonly body: string;
  readonly createdAt: string | null;
  readonly url: string | null;
}

export interface GitHubPr {
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state: string;
  readonly isDraft: boolean;
  readonly mergeable: string | null;
  readonly reviewDecision: string | null;
  readonly baseRefName: string;
  readonly headRefName: string;
  readonly checks: readonly GitHubCheck[];
  readonly comments: readonly GitHubComment[];
}

export interface GitHubStatus {
  readonly directory: string;
  readonly branch: string | null;
  readonly dirtyFiles: number;
  readonly upstream: string | null;
  readonly ahead: number | null;
  readonly behind: number | null;
  readonly ghAvailable: boolean;
  readonly ghError?: string;
  readonly repo: {
    readonly nameWithOwner: string;
    readonly url: string;
    readonly defaultBranch: string | null;
  } | null;
  readonly repoError?: string;
  readonly pr: GitHubPr | null;
  readonly prError?: string;
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function str(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** Validate the status payload; malformed shapes degrade to null (panel says so). */
export function parseGitHubStatus(raw: unknown): GitHubStatus | null {
  const root = record(raw);
  if (!root || typeof root.directory !== "string") return null;
  const repoRaw = record(root.repo);
  const prRaw = record(root.pr);
  const checks: GitHubCheck[] = [];
  if (prRaw && Array.isArray(prRaw.checks)) {
    for (const entry of prRaw.checks) {
      const check = record(entry);
      if (!check || typeof check.name !== "string") continue;
      checks.push({
        name: check.name,
        status: str(check.status) ?? "",
        conclusion: str(check.conclusion),
        url: str(check.url),
      });
    }
  }
  const comments: GitHubComment[] = [];
  if (prRaw && Array.isArray(prRaw.comments)) {
    for (const entry of prRaw.comments) {
      const comment = record(entry);
      if (!comment) continue;
      comments.push({
        author: str(comment.author) ?? "unknown",
        body: typeof comment.body === "string" ? comment.body : "",
        createdAt: str(comment.createdAt),
        url: str(comment.url),
      });
    }
  }
  const pr: GitHubPr | null =
    prRaw && num(prRaw.number) !== null
      ? {
          number: num(prRaw.number) ?? 0,
          title: str(prRaw.title) ?? "",
          url: str(prRaw.url) ?? "",
          state: str(prRaw.state) ?? "OPEN",
          isDraft: prRaw.isDraft === true,
          mergeable: str(prRaw.mergeable),
          reviewDecision: str(prRaw.reviewDecision),
          baseRefName: str(prRaw.baseRefName) ?? "",
          headRefName: str(prRaw.headRefName) ?? "",
          checks,
          comments,
        }
      : null;
  return {
    directory: root.directory,
    branch: str(root.branch),
    dirtyFiles: num(root.dirtyFiles) ?? 0,
    upstream: str(root.upstream),
    ahead: num(root.ahead),
    behind: num(root.behind),
    ghAvailable: root.ghAvailable === true,
    ...(str(root.ghError) ? { ghError: str(root.ghError) ?? undefined } : {}),
    repo:
      repoRaw && str(repoRaw.nameWithOwner)
        ? {
            nameWithOwner: str(repoRaw.nameWithOwner) ?? "",
            url: str(repoRaw.url) ?? "",
            defaultBranch: str(repoRaw.defaultBranch),
          }
        : null,
    ...(str(root.repoError) ? { repoError: str(root.repoError) ?? undefined } : {}),
    pr,
    ...(str(root.prError) ? { prError: str(root.prError) ?? undefined } : {}),
  };
}

export type CheckTone = "pass" | "fail" | "pending" | "neutral";

export function checkTone(check: GitHubCheck): CheckTone {
  if (check.status !== "COMPLETED") return "pending";
  switch (check.conclusion) {
    case "SUCCESS":
      return "pass";
    case "FAILURE":
    case "TIMED_OUT":
    case "ACTION_REQUIRED":
    case "STARTUP_FAILURE":
      return "fail";
    default:
      return "neutral";
  }
}

export interface ChecksSummary {
  readonly total: number;
  readonly passed: number;
  readonly failed: number;
  readonly pending: number;
  readonly label: string;
}

export function summarizeChecks(checks: readonly GitHubCheck[]): ChecksSummary {
  let passed = 0;
  let failed = 0;
  let pending = 0;
  for (const check of checks) {
    const tone = checkTone(check);
    if (tone === "pass") passed += 1;
    else if (tone === "fail") failed += 1;
    else if (tone === "pending") pending += 1;
  }
  const label =
    checks.length === 0
      ? "No checks reported"
      : failed > 0
        ? `${failed} failing · ${passed} passing${pending > 0 ? ` · ${pending} running` : ""}`
        : pending > 0
          ? `${pending} running · ${passed} passing`
          : `${passed} passing`;
  return { total: checks.length, passed, failed, pending, label };
}

/** Branch chip text: branch + dirty/ahead/behind, honest when unknown. */
export function branchChipLabel(status: GitHubStatus): string {
  if (!status.branch) return "Detached HEAD";
  const parts = [status.branch];
  if (status.dirtyFiles > 0) parts.push(`${status.dirtyFiles} uncommitted`);
  if (status.ahead !== null && status.ahead > 0) parts.push(`${status.ahead} ahead`);
  if (status.behind !== null && status.behind > 0) parts.push(`${status.behind} behind`);
  if (!status.upstream) parts.push("not pushed yet");
  return parts.join(" · ");
}

/**
 * What the confirm dialog must say before a push / PR. Pure so the wording
 * (branch, repo, dirty warning) is testable and never understates the action.
 */
export function pushConfirmText(status: GitHubStatus): string {
  const repo = status.repo?.nameWithOwner ?? "origin";
  const dirty =
    status.dirtyFiles > 0
      ? ` ${status.dirtyFiles} uncommitted change(s) stay local — only committed work is pushed.`
      : "";
  return `Push branch ${status.branch ?? "?"} to ${repo} (git push -u origin HEAD)?${dirty}`;
}

export function prConfirmText(status: GitHubStatus, title: string): string {
  const repo = status.repo?.nameWithOwner ?? "the repository";
  const base = status.repo?.defaultBranch ?? "the default branch";
  const named = title.trim() ? ` titled “${title.trim()}”` : " using the branch commits as title/body (--fill)";
  return `Open a pull request on ${repo} from ${status.branch ?? "?"} into ${base}${named}? This publishes the branch name, title and description on GitHub.`;
}
