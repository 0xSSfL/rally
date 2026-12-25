import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";

import { useProjectsChanged } from "../components/AddProjectDialog";
import { Icon } from "../components/icons";
import { Badge, Button, EmptyState, Page } from "../components/ui";
import {
  announceProjectsChanged,
  createSession,
  dedupeProjects,
  errorMessage,
  getActiveProjectId,
  isAbsolutePath,
  listLocalProjects,
  listProjects,
  migrateLocalProject,
  openProjectDialog,
  removeLocalProject,
  setActiveProjectId,
  type LocalProject,
  type ProjectInfo,
} from "../lib/api";
import { useConnection, useRemote } from "../lib/hooks";

export default function ProjectsPage() {
  const navigate = useNavigate();
  const { data: serverProjects, loading, error: loadError, reload } = useRemote(listProjects, [], []);
  const connection = useConnection();
  const [localProjects, setLocalProjects] = useState<LocalProject[]>(() => listLocalProjects());
  const [notice, setNotice] = useState<string | null>(null);
  const [confirmingId, setConfirmingId] = useState<string | null>(null);
  const [startingId, setStartingId] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(() => getActiveProjectId());

  // The shared dialog can run from the sidebar on any page; refresh whenever
  // it (or a removal here) changes the project store.
  useProjectsChanged(() => {
    setLocalProjects(listLocalProjects());
    setActiveId(getActiveProjectId());
    reload();
  });

  // Clicking a card opens a new thread in that project, scoped to its
  // folder. A legacy local entry is registered with the server first
  // (migrate-on-open). The project becomes active only after the thread
  // actually started: a failure leaves the previous active project alone
  // and says why, with the server's message.
  const startThread = async (project: ProjectInfo) => {
    if (startingId) return;
    setNotice(null);
    setStartingId(project.id);
    let registered: ProjectInfo | undefined;
    let directory: string | undefined;
    try {
      const local = (project as LocalProject).local === true ? (project as LocalProject) : undefined;
      registered = local ? await migrateLocalProject(local) : project;
      directory = registered.directory ?? registered.worktree ?? registered.canonical;
      if (!directory || !isAbsolutePath(directory)) {
        // Never start the thread in the server's working directory while
        // labelling it as this project's.
        throw new Error("the server did not report a folder for this project");
      }
      const session = await createSession({ location: { directory } });
      setActiveProjectId(registered.id, directory);
      setActiveId(registered.id);
      if (local) {
        setLocalProjects(listLocalProjects());
        reload();
      }
      await navigate({ to: "/thread/$id", params: { id: session.id } });
    } catch (cause) {
      // The active project does not switch on failure. The one exception is
      // continuity: if the active project was this legacy local entry and it
      // migrated before the session failed, follow it to its server id.
      if (registered && getActiveProjectId() === project.id && registered.id !== project.id) {
        setActiveProjectId(registered.id, directory);
        setActiveId(registered.id);
        setLocalProjects(listLocalProjects());
        reload();
      }
      setNotice(
        `Could not start a thread in ${project.name ?? project.id}: ${errorMessage(cause)}`,
      );
    } finally {
      setStartingId(null);
    }
  };

  // Server rows win over legacy local entries for the same folder; the
  // local copy is pruned when the project is next opened/added.
  const projects = dedupeProjects([...serverProjects, ...localProjects]);
  const visibleLocal = projects.filter(
    (project): project is LocalProject => (project as LocalProject).local === true,
  );
  const localIds = new Set(visibleLocal.map((project) => project.id));

  const handleRemove = (project: LocalProject) => {
    // removeLocalProject also clears the active project when it was this one.
    removeLocalProject(project.id);
    setLocalProjects((current) => current.filter((item) => item.id !== project.id));
    setActiveId(getActiveProjectId());
    setConfirmingId(null);
    announceProjectsChanged();
    setNotice(`Removed local project ${project.name}. The folder stays on disk.`);
  };

  return (
    <Page
      title="Projects"
      description="Workspaces known to the rally server."
      actions={
        <Button variant="primary" onClick={() => openProjectDialog("add")}>
          <Icon name="plus" className="size-4" />
          Add project
        </Button>
      }
    >
      {loadError && projects.length === 0 && !loading ? (
        <EmptyState
          icon="folder"
          title="Could not load projects"
          description={`${loadError} Your projects are not gone — this is a loading failure, not an empty list.`}
          action={
            <Button variant="primary" onClick={reload}>
              <Icon name="refresh" className="size-4" />
              Retry
            </Button>
          }
        />
      ) : loading && projects.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Loading projects…</p>
      ) : connection.status === "offline" && projects.length === 0 ? (
        <EmptyState
          icon="folder"
          title="Can't reach the rally server"
          description="Your projects are not gone — the server did not answer. Use Retry in the banner above once it is running again."
        />
      ) : projects.length === 0 ? (
        <EmptyState
          icon="folder"
          title="No projects"
          description="Open a folder on this machine to start a thread in its workspace."
          action={
            <div className="flex items-center gap-3">
              <Button variant="primary" onClick={() => openProjectDialog("add")}>
                <Icon name="plus" className="size-4" />
                Add project
              </Button>
              <Link to="/welcome" className="text-sm text-accent hover:underline">
                Open setup
              </Link>
            </div>
          }
        />
      ) : (
        <>
          {loadError && (
            <p role="alert" className="mx-auto mb-3 flex max-w-4xl items-center gap-2 text-sm text-danger">
              <span className="min-w-0 flex-1">Could not load server projects: {loadError}</span>
              <Button size="xs" variant="secondary" onClick={reload}>
                Retry
              </Button>
            </p>
          )}
          <div className="mx-auto mb-3 flex max-w-4xl items-center gap-2 text-sm">
            <span className="font-medium text-foreground">All projects</span>
            <span className="tabular-nums text-muted">· {projects.length}</span>
            {visibleLocal.length > 0 && (
              <span className="ml-auto flex items-center gap-1.5 text-xs text-muted">
                <Badge tone="accent">local</Badge> saved in this app
              </span>
            )}
          </div>
          <div className="mx-auto grid max-w-4xl gap-3 sm:grid-cols-2">
            {projects.map((project) => {
              const local = localIds.has(project.id)
                ? visibleLocal.find((item) => item.id === project.id)
                : undefined;
              const confirming = confirmingId === project.id;
              const starting = startingId === project.id;
              return (
                <div
                  key={project.id}
                  className="flex flex-col rounded-lg border border-border bg-surface p-4 transition-colors hover:border-accent/40"
                >
                  <button
                    type="button"
                    onClick={() => void startThread(project)}
                    disabled={startingId !== null}
                    aria-label={`Start a new thread in ${project.name ?? project.id}`}
                    title="Start a new thread in this project"
                    className="flex w-full items-start gap-3 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-60"
                  >
                    <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent/15 text-accent">
                      <Icon name="folder" className="size-4" />
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="flex items-center gap-2">
                        <span className="truncate text-sm font-medium text-foreground" title={project.name ?? project.worktree ?? project.id}>
                          {project.name ?? project.worktree ?? project.id}
                        </span>
                        {local && <Badge tone="accent">local</Badge>}
                        {activeId === project.id && <Badge tone="muted">active</Badge>}
                      </span>
                      <span
                        className="block truncate text-11 text-muted"
                        title={project.worktree ?? undefined}
                      >
                        {project.worktree ?? project.id}
                      </span>
                      {local?.git && (
                        <span
                          className="mt-0.5 flex items-center gap-1 truncate text-11 text-muted"
                          title={local.git}
                        >
                          <Icon name="link" className="size-3 shrink-0" />
                          {local.git}
                        </span>
                      )}
                    </span>
                    <Icon name="arrowRight" className="mt-1 size-4 shrink-0 text-muted" />
                  </button>

                  {local && confirming ? (
                    <div className="mt-3 rounded-lg border border-border bg-canvas p-2.5">
                      <p className="text-xs text-foreground">
                        Remove {local.name}? The folder stays on disk.
                      </p>
                      <div className="mt-2 flex gap-2">
                        <Button size="xs" variant="ghost" onClick={() => setConfirmingId(null)}>
                          Cancel
                        </Button>
                        <Button size="xs" variant="secondary" onClick={() => handleRemove(local)}>
                          Remove project
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <div className="mt-3 flex items-center justify-between border-t border-border pt-2">
                      <Button
                        size="xs"
                        variant="ghost"
                        disabled={startingId !== null}
                        onClick={() => void startThread(project)}
                      >
                        <Icon name="chat" className="size-3.5" />
                        {starting ? "Starting…" : "New thread"}
                      </Button>
                      {local && (
                        <Button size="xs" variant="ghost" onClick={() => setConfirmingId(local.id)}>
                          <Icon name="trash" className="size-3.5" />
                          Remove
                        </Button>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </>
      )}

      {notice && (
        <div
          role="status"
          className="fixed bottom-4 right-4 z-[60] flex max-w-sm items-start gap-3 rounded-lg border border-border bg-raised p-3 text-sm text-foreground shadow-xl"
        >
          <Icon name="info" className="mt-0.5 size-4 shrink-0 text-accent" />
          <span className="min-w-0 flex-1">{notice}</span>
          <button
            type="button"
            aria-label="Dismiss notice"
            onClick={() => setNotice(null)}
            className="shrink-0 rounded text-muted outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="x" className="size-4" />
          </button>
        </div>
      )}
    </Page>
  );
}
