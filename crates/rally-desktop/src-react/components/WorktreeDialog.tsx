/** Worktrees for one project: list, create (branch + isolated checkout),
 * open a thread scoped to a worktree, remove (force only after confirm).
 * Backend: GET/POST/DELETE /api/worktree. */
import { useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useState } from "react";

import {
  api,
  ApiError,
  createSession,
  createWorktree,
  errorMessage,
  listWorktrees,
  removeWorktree,
  setActiveProjectId,
  type ProjectInfo,
  type WorktreeInfo,
} from "../lib/api";
import { useFocusTrap } from "../lib/useFocusTrap";
import { isMainCheckout, slugifyBranch, worktreeName } from "../lib/worktree";
import { Icon } from "./icons";
import { showLocalToast } from "./Notifications";

interface InspectRow {
  directory: string;
  branch: string | null;
  dirtyFiles: number;
  merged: boolean;
  ahead: number | null;
  main: boolean;
}

interface InspectResult {
  mainBranch: string | null;
  worktrees: InspectRow[];
}

export default function WorktreeDialog({
  project,
  onClose,
}: {
  project: ProjectInfo;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const dialogRef = useFocusTrap<HTMLDivElement>();
  const [worktrees, setWorktrees] = useState<WorktreeInfo[] | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [forceRemove, setForceRemove] = useState<string | null>(null);
  const [inspect, setInspect] = useState<InspectResult | null>(null);
  const [inspectError, setInspectError] = useState("");
  const [confirmMerge, setConfirmMerge] = useState<string | null>(null);
  const [confirmCleanup, setConfirmCleanup] = useState(false);
  const [notice, setNotice] = useState("");
  const mainDirectory = project.worktree ?? project.canonical;
  const mainBranch = inspect?.mainBranch ?? "main";
  const inspectByDirectory = new Map(
    (inspect?.worktrees ?? []).map((row) => [row.directory, row]),
  );

  const refresh = useCallback(async () => {
    try {
      setWorktrees(await listWorktrees(project.id));
    } catch (cause) {
      setError(errorMessage(cause));
      setWorktrees([]);
    }
    // Branch/dirty/merged per worktree drives merge + cleanup. If the
    // server cannot inspect (old server, not a repo), say so and hide
    // those actions rather than guessing.
    if (mainDirectory) {
      try {
        const result = await api<InspectResult>(
          `/rally/worktree/inspect?directory=${encodeURIComponent(mainDirectory)}`,
        );
        setInspect(result);
        setInspectError("");
      } catch (cause) {
        setInspect(null);
        setInspectError(errorMessage(cause));
      }
    }
  }, [project.id, mainDirectory]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const create = async () => {
    const branch = slugifyBranch(name);
    setBusy("create");
    setError("");
    try {
      const created = await createWorktree({
        projectID: project.id,
        ...(name.trim() ? { name: name.trim() } : {}),
        ...(branch ? { branch } : {}),
      });
      setName("");
      showLocalToast({ title: "Worktree created", body: created.directory });
      await refresh();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const openThread = async (directory: string) => {
    setBusy(directory);
    setError("");
    try {
      const session = await createSession({
        title: `Worktree: ${worktreeName(directory)}`,
        location: { directory },
      });
      setActiveProjectId(project.id, directory);
      onClose();
      await navigate({ to: "/thread/$id", params: { id: session.id } });
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (directory: string, force: boolean) => {
    setBusy(directory);
    setError("");
    try {
      await removeWorktree({ projectID: project.id, directory, force });
      setConfirmRemove(null);
      setForceRemove(null);
      showLocalToast({ title: "Worktree removed", body: directory });
      await refresh();
    } catch (cause) {
      if (cause instanceof ApiError && cause.forceRequired && !force) {
        // Dirty worktree: explicit second confirm before destroying changes.
        setForceRemove(directory);
        setError(
          `${errorMessage(cause)} Removing it will discard uncommitted changes in that worktree.`,
        );
      } else {
        setError(errorMessage(cause));
      }
    } finally {
      setBusy(null);
    }
  };

  const merge = async (branch: string) => {
    if (!mainDirectory) return;
    setBusy(`merge:${branch}`);
    setError("");
    setNotice("");
    try {
      const result = await api<{ merged: string; into: string }>("/rally/worktree/merge", {
        method: "POST",
        body: { directory: mainDirectory, branch, confirm: true },
      });
      setConfirmMerge(null);
      setNotice(`Merged ${result.merged} into ${result.into}. The worktree is still there — clean it up below when ready.`);
      showLocalToast({ title: "Merged", body: `${result.merged} → ${result.into}` });
      await refresh();
    } catch (cause) {
      // Dirty/conflict refusals land here verbatim; server rolled back.
      setError(errorMessage(cause));
      setConfirmMerge(null);
    } finally {
      setBusy(null);
    }
  };

  const cleanup = async () => {
    if (!mainDirectory) return;
    setBusy("cleanup");
    setError("");
    setNotice("");
    try {
      const result = await api<{
        removed: { directory: string; branch: string }[];
        skipped: { directory: string; branch: string | null; reason: string }[];
      }>("/rally/worktree/cleanup", {
        method: "POST",
        body: { directory: mainDirectory, confirm: true },
      });
      setConfirmCleanup(false);
      const removedText =
        result.removed.length > 0
          ? `Removed ${result.removed.map((row) => row.branch).join(", ")}. `
          : "Nothing was removed. ";
      const skippedText =
        result.skipped.length > 0
          ? `Kept: ${result.skipped.map((row) => `${row.branch ?? row.directory} (${row.reason})`).join("; ")}.`
          : "";
      setNotice(removedText + skippedText);
      await refresh();
    } catch (cause) {
      setError(errorMessage(cause));
      setConfirmCleanup(false);
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="fixed inset-0 z-50">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget && !busy) onClose();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div
          ref={dialogRef}
          tabIndex={-1}
          role="dialog"
          aria-modal="true"
          aria-label={`Worktrees for ${project.name ?? project.id}`}
          className="pointer-events-auto flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl"
        >
          <header className="flex shrink-0 items-start gap-3 border-b border-border px-5 py-4">
            <span className="grid size-8 shrink-0 place-items-center rounded-lg border border-border bg-surface text-accent">
              <Icon name="branch" className="size-4" />
            </span>
            <div className="min-w-0 flex-1">
              <h2 className="truncate text-base font-semibold text-foreground">
                Worktrees — {project.name ?? project.id}
              </h2>
              <p className="mt-0.5 text-sm text-muted">
                Isolated checkouts on their own branch. Edits there never touch the main
                checkout.
              </p>
            </div>
            <button
              type="button"
              onClick={onClose}
              aria-label="Close worktrees"
              className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
            >
              <Icon name="x" className="size-4" />
            </button>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            {error && (
              <p role="alert" className="mb-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger">
                {error}
              </p>
            )}
            {notice && (
              <p className="mb-3 rounded-lg border border-border bg-surface px-3 py-2 text-sm text-foreground">
                {notice}
              </p>
            )}
            {inspectError && (
              <p className="mb-3 text-xs text-muted">
                Merge/cleanup unavailable: the server could not inspect worktree
                branches ({inspectError}).
              </p>
            )}
            {worktrees === null ? (
              <p className="text-sm text-muted">Loading worktrees…</p>
            ) : worktrees.length === 0 ? (
              <p className="text-sm text-muted">
                No worktrees yet. Create one below — it gets its own branch and folder.
              </p>
            ) : (
              <ul className="flex flex-col gap-2">
                {worktrees.map((worktree) => {
                  const main = isMainCheckout(worktree.directory, project.worktree);
                  const confirming = confirmRemove === worktree.directory;
                  const forcing = forceRemove === worktree.directory;
                  return (
                    <li
                      key={worktree.directory}
                      className="rounded-xl border border-border bg-surface/60 px-3 py-2.5"
                    >
                      <div className="flex min-w-0 items-center gap-2">
                        <Icon name="branch" className="size-4 shrink-0 text-muted" />
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-sm font-medium text-foreground">
                            {worktreeName(worktree.directory)}
                            {main && <span className="ml-2 text-3xs uppercase text-muted">main checkout</span>}
                          </span>
                          <span dir="ltr" title={worktree.directory} className="bidi-isolate block truncate text-xs text-muted">
                            {worktree.directory}
                          </span>
                        </span>
                        <button
                          type="button"
                          disabled={busy !== null}
                          onClick={() => void openThread(worktree.directory)}
                          className="h-8 shrink-0 whitespace-nowrap rounded-md border border-border bg-canvas px-2.5 text-xs font-medium text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
                        >
                          Open thread
                        </button>
                        {!main &&
                          (confirming || forcing ? (
                            <>
                              <button
                                type="button"
                                disabled={busy !== null}
                                onClick={() => void remove(worktree.directory, forcing)}
                                className="h-8 shrink-0 whitespace-nowrap rounded-md bg-danger-fill px-2.5 text-xs font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
                              >
                                {forcing ? "Force remove" : "Confirm remove"}
                              </button>
                              <button
                                type="button"
                                disabled={busy !== null}
                                onClick={() => {
                                  setConfirmRemove(null);
                                  setForceRemove(null);
                                }}
                                className="h-8 shrink-0 rounded-md border border-border px-2.5 text-xs text-muted outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
                              >
                                Keep
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              disabled={busy !== null}
                              onClick={() => setConfirmRemove(worktree.directory)}
                              aria-label={`Remove worktree ${worktreeName(worktree.directory)}`}
                              title="Remove worktree"
                              className="grid size-8 shrink-0 place-items-center rounded-md border border-border text-muted outline-none hover:text-danger focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
                            >
                              <Icon name="trash" className="size-4" />
                            </button>
                          ))}
                      </div>
                      {!main &&
                        (() => {
                          const row = inspectByDirectory.get(worktree.directory);
                          if (!row) return null;
                          const merging = confirmMerge === worktree.directory;
                          return (
                            <div className="mt-2 border-t border-border/60 pt-2">
                              <p className="flex flex-wrap items-center gap-1.5 text-xs text-muted">
                                {row.branch && (
                                  <span dir="ltr" className="bidi-isolate rounded-full border border-border bg-canvas px-2 py-0.5 font-mono text-2xs text-foreground">
                                    {row.branch}
                                  </span>
                                )}
                                <span>
                                  {row.dirtyFiles > 0
                                    ? `${row.dirtyFiles} uncommitted change(s)`
                                    : "clean"}
                                  {" · "}
                                  {row.merged
                                    ? `merged into ${mainBranch}`
                                    : row.ahead !== null
                                      ? `${row.ahead} commit(s) ahead of ${mainBranch}, not merged`
                                      : `not merged into ${mainBranch}`}
                                </span>
                              </p>
                              {row.branch && !row.merged && !merging && (
                                <button
                                  type="button"
                                  disabled={busy !== null}
                                  onClick={() => setConfirmMerge(worktree.directory)}
                                  className="mt-2 h-8 rounded-md border border-border bg-canvas px-2.5 text-xs font-medium text-foreground outline-none hover:bg-raised disabled:opacity-40"
                                >
                                  Merge into {mainBranch}…
                                </button>
                              )}
                              {merging && row.branch && (
                                <div
                                  role="alertdialog"
                                  aria-label={`Confirm merge of ${row.branch} into ${mainBranch}`}
                                  className="mt-2 rounded-md border border-border bg-canvas p-2.5"
                                >
                                  <p className="text-xs text-foreground">
                                    Merge <span dir="ltr" className="bidi-isolate font-mono">{row.branch}</span> into{" "}
                                    <span dir="ltr" className="bidi-isolate font-mono">{mainBranch}</span> in the main
                                    checkout? Rally refuses if either side has uncommitted
                                    changes, and rolls back cleanly on conflicts.
                                  </p>
                                  <div className="mt-2 flex gap-2">
                                    <button
                                      type="button"
                                      disabled={busy !== null}
                                      onClick={() => void merge(row.branch ?? "")}
                                      className="h-8 rounded-md bg-primary px-2.5 text-xs font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
                                    >
                                      {busy === `merge:${row.branch}` ? "Merging…" : `Yes, merge into ${mainBranch}`}
                                    </button>
                                    <button
                                      type="button"
                                      disabled={busy !== null}
                                      onClick={() => setConfirmMerge(null)}
                                      className="h-8 rounded-md border border-border px-2.5 text-xs text-muted outline-none hover:text-foreground disabled:opacity-40"
                                    >
                                      Cancel
                                    </button>
                                  </div>
                                </div>
                              )}
                            </div>
                          );
                        })()}
                    </li>
                  );
                })}
              </ul>
            )}

            {inspect && (worktrees?.length ?? 0) > 0 && (
              <div className="mt-4 rounded-xl border border-border bg-surface/60 px-3 py-2.5">
                <p className="text-sm font-medium text-foreground">Clean up merged worktrees</p>
                <p className="mt-0.5 text-xs text-muted">
                  Removes only worktrees that are clean and already merged into{" "}
                  {mainBranch} (branch deleted with safe <code dir="ltr" className="bidi-isolate">git branch -d</code>).
                  Dirty or unmerged worktrees are kept, with the reason shown.
                </p>
                {confirmCleanup ? (
                  <div
                    role="alertdialog"
                    aria-label="Confirm worktree cleanup"
                    className="mt-2 rounded-md border border-border bg-canvas p-2.5"
                  >
                    <p className="text-xs text-foreground">
                      Run guarded cleanup now? Only clean, merged-into-{mainBranch}{" "}
                      worktrees are removed — nothing is force-removed.
                    </p>
                    <div className="mt-2 flex gap-2">
                      <button
                        type="button"
                        disabled={busy !== null}
                        onClick={() => void cleanup()}
                        className="h-8 rounded-md bg-primary px-2.5 text-xs font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
                      >
                        {busy === "cleanup" ? "Cleaning up…" : "Yes, clean up merged"}
                      </button>
                      <button
                        type="button"
                        disabled={busy !== null}
                        onClick={() => setConfirmCleanup(false)}
                        className="h-8 rounded-md border border-border px-2.5 text-xs text-muted outline-none hover:text-foreground disabled:opacity-40"
                      >
                        Cancel
                      </button>
                    </div>
                  </div>
                ) : (
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => setConfirmCleanup(true)}
                    className="mt-2 h-8 rounded-md border border-border bg-canvas px-2.5 text-xs font-medium text-foreground outline-none hover:bg-raised disabled:opacity-40"
                  >
                    Clean up merged…
                  </button>
                )}
              </div>
            )}

            <form
              className="mt-4 flex min-w-0 gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                void create();
              }}
            >
              <input
                value={name}
                onChange={(event) => setName(event.currentTarget.value)}
                placeholder="New worktree name (e.g. fix login)"
                aria-label="New worktree name"
                className="h-9 min-w-0 flex-1 rounded-md border border-border bg-surface px-2.5 text-sm text-foreground outline-none placeholder:text-muted focus:border-primary/70 focus-visible:ring-1 focus-visible:ring-primary"
              />
              <button
                type="submit"
                disabled={busy !== null}
                className="h-9 shrink-0 whitespace-nowrap rounded-md bg-primary px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
              >
                {busy === "create" ? "Creating…" : "Create worktree"}
              </button>
            </form>
            {name.trim() && (
              <p className="mt-1.5 text-xs text-muted">
                Branch: <code dir="ltr" className="bidi-isolate text-foreground">{slugifyBranch(name) || "—"}</code>
              </p>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
