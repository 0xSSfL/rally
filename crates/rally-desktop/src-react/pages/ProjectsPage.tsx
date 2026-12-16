import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { useProjectsChanged } from "../components/AddProjectDialog";
import { Icon } from "../components/icons";
import { Badge, Button, EmptyState, Page } from "../components/ui";
import {
  announceProjectsChanged,
  listLocalProjects,
  listProjects,
  openProjectDialog,
  removeLocalProject,
  type LocalProject,
} from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ProjectsPage() {
  const { data: serverProjects, loading, reload } = useRemote(listProjects, [], []);
  const [localProjects, setLocalProjects] = useState<LocalProject[]>(() => listLocalProjects());
  const [notice, setNotice] = useState<string | null>(null);
  const [confirmingId, setConfirmingId] = useState<string | null>(null);

  // The shared dialog can run from the sidebar on any page; refresh whenever
  // it (or a removal here) changes the project store.
  useProjectsChanged(() => {
    setLocalProjects(listLocalProjects());
    reload();
  });

  const serverPaths = new Set(
    serverProjects.map((project) => (project.worktree ?? project.id).replace(/[\\/]+$/, "").toLowerCase()),
  );
  const visibleLocal = localProjects.filter((project) => {
    const key = project.worktree.replace(/[\\/]+$/, "").toLowerCase();
    return !serverPaths.has(key);
  });
  const projects = [...serverProjects, ...visibleLocal];
  const localIds = new Set(visibleLocal.map((project) => project.id));

  const handleRemove = (project: LocalProject) => {
    removeLocalProject(project.id);
    setLocalProjects((current) => current.filter((item) => item.id !== project.id));
    setConfirmingId(null);
    announceProjectsChanged();
    setNotice(`Removed local project ${project.name}. The folder stays on disk.`);
  };

  return (
    <Page
      eyebrow="Workspace"
      title="Projects"
      description="Workspaces known to the rally server."
      actions={
        <>
          <Button variant="secondary" onClick={() => openProjectDialog("create")}>
            <Icon name="folder" className="size-4" />
            Import from folder
          </Button>
          <Button variant="primary" onClick={() => openProjectDialog("create")}>
            <Icon name="plus" className="size-4" />
            Add project
          </Button>
        </>
      }
    >
      {loading && projects.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Loading projects…</p>
      ) : projects.length === 0 ? (
        <EmptyState
          icon="folder"
          title="No projects"
          description="Open a folder on this machine to start a thread in its workspace."
          action={
            <div className="flex items-center gap-3">
              <Button variant="primary" onClick={() => openProjectDialog("create")}>
                <Icon name="plus" className="size-4" />
                Open project
              </Button>
              <Link to="/welcome" className="text-sm text-accent hover:underline">
                Open setup
              </Link>
            </div>
          }
        />
      ) : (
        <>
          <div className="mx-auto mb-3 flex max-w-4xl items-center gap-2 text-sm">
            <span className="font-medium text-foreground">All projects</span>
            <span className="text-muted">· {projects.length}</span>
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
              return (
                <div key={project.id} className="rounded-lg border border-border bg-surface p-4">
                  <div className="flex items-start gap-3">
                    <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent/15 text-accent">
                      <Icon name="folder" className="size-4" />
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <p className="truncate text-sm font-medium text-foreground">
                          {project.name ?? project.worktree ?? project.id}
                        </p>
                        {local && <Badge tone="accent">local</Badge>}
                      </div>
                      <p
                        className="truncate text-11 text-muted"
                        title={project.worktree ?? undefined}
                      >
                        {project.worktree ?? project.id}
                      </p>
                      {local?.git && (
                        <p
                          className="mt-0.5 flex items-center gap-1 truncate text-11 text-muted"
                          title={local.git}
                        >
                          <Icon name="link" className="size-3 shrink-0" />
                          {local.git}
                        </p>
                      )}
                    </div>
                  </div>

                  {local && (
                    confirming ? (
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
                        <Button size="xs" variant="ghost" onClick={() => setConfirmingId(local.id)}>
                          <Icon name="trash" className="size-3.5" />
                          Remove
                        </Button>
                      </div>
                    )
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
