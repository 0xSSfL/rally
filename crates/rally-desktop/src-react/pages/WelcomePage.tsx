import { Link, useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";

import { Icon } from "../components/icons";
import { Button, ErrorState, Skeleton } from "../components/ui";
import { api, listProjects, type AgentInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";

function WelcomeSection({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="grid gap-x-10 border-b border-border/60 py-4 sm:grid-cols-[6rem_minmax(0,1fr)]">
      <h2 className="text-sm leading-10 text-muted-foreground">{title}</h2>
      <div className="min-w-0">{children}</div>
    </section>
  );
}

function RowIcon({ children }: { children: ReactNode }) {
  return (
    <span className="flex size-5 shrink-0 items-center justify-center text-muted-foreground">
      {children}
    </span>
  );
}

/**
 * First-run overview (audit W8/W10). This page only reports what the server
 * already has — agents it detected, projects it knows — and points at the
 * one agent flow (/connect-agent). It used to offer an "import projects"
 * selection that imported nothing, and a footer claiming anonymous usage
 * data collection with a privacy-policy link; neither was true, both are
 * gone. Merging this with the startup gate and /connect into a single
 * onboarding flow is still the right long-term move.
 */
export default function WelcomePage() {
  const navigate = useNavigate();
  // listAgents degrades to [] on failure, which would read as "no agents
  // detected" when the server simply did not answer. Load through api()
  // so a failure is an error state with Retry, distinct from empty.
  const {
    data: agents,
    loading: agentsLoading,
    error: agentsError,
    reload: reloadAgents,
  } = useRemote<AgentInfo[]>(
    async () => {
      const value = await api<unknown>("/agent");
      return Array.isArray(value) ? (value as AgentInfo[]) : [];
    },
    [],
    [],
  );
  const {
    data: projects,
    loading: projectsLoading,
    error: projectsError,
    reload: reloadProjects,
  } = useRemote(listProjects, [], []);

  return (
    <main className="min-h-0 flex-1 overflow-y-auto bg-canvas">
      <div className="mx-auto flex min-h-full w-full max-w-3xl flex-col px-6 pt-12 pb-8 sm:pt-20">
        <h1 className="text-xl font-semibold tracking-tight text-foreground">
          Welcome to Rally GUI
        </h1>
        <p className="mt-1.5 text-sm text-muted-foreground">
          Setting up <span className="text-foreground">this computer</span>.
        </p>

        <div className="mt-10 border-t border-border/60">
          <WelcomeSection title="Agents">
            {agentsLoading && agents.length === 0 ? (
              <div aria-busy="true" className="space-y-1 py-1">
                <span role="status" className="sr-only">Checking for agents…</span>
                {[0, 1].map((row) => (
                  <div key={row} className="flex min-h-10 items-center gap-3">
                    <Skeleton className="size-5 shrink-0" />
                    <Skeleton className="h-3.5 w-40 max-w-full" />
                    <Skeleton className="ms-auto h-3.5 w-14 shrink-0" />
                  </div>
                ))}
              </div>
            ) : agentsError && agents.length === 0 ? (
              <ErrorState
                compact
                title="Could not load agents"
                description="The server did not answer, so detected agents are unknown — not none."
                onRetry={reloadAgents}
              />
            ) : agents.length === 0 ? (
              <p className="text-sm leading-10 text-muted">No agents detected yet.</p>
            ) : (
              agents.map((agent) => (
                <div key={agent.id} className="flex min-h-10 items-center gap-3">
                  <RowIcon>
                    <Icon name="bot" className="size-4" />
                  </RowIcon>
                  <div className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-medium text-foreground" title={agent.name ?? agent.id}>
                      {agent.name ?? agent.id}
                    </span>
                    {agent.description && (
                      <p className="line-clamp-1 text-sm text-muted">{agent.description}</p>
                    )}
                  </div>
                  <span className="inline-flex items-center gap-1.5 text-sm font-medium text-success">
                    <Icon name="check" className="size-3.5" />
                    Ready
                  </span>
                </div>
              ))
            )}
            <div className="flex min-h-10 items-center gap-3">
              <RowIcon>
                <Icon name="plus" className="size-4" />
              </RowIcon>
              <Link to="/connect-agent" className="inline-flex min-h-8 items-center text-sm text-muted hover:text-foreground">
                See available agents
              </Link>
            </div>
          </WelcomeSection>

          <WelcomeSection title="Projects">
            {projectsLoading && projects.length === 0 ? (
              <div aria-busy="true" className="space-y-1 py-1">
                <span role="status" className="sr-only">Looking for projects…</span>
                {[0, 1].map((row) => (
                  <div key={row} className="flex min-h-9 items-center gap-3 px-2">
                    <Skeleton className="size-5 shrink-0" />
                    <Skeleton className="h-3.5 w-52 max-w-full" />
                  </div>
                ))}
              </div>
            ) : projectsError && projects.length === 0 ? (
              <ErrorState
                compact
                title="Could not load projects"
                description="The server did not answer, so registered projects are unknown — not none."
                onRetry={reloadProjects}
              />
            ) : (
              <p className="text-sm leading-10 text-muted">
                {projects.length === 0
                  ? "No projects registered on the server yet."
                  : `${projects.length} project${projects.length === 1 ? "" : "s"} already known to your server:`}
              </p>
            )}
            <div className="space-y-0.5">
              {projects.map((project) => (
                <div key={project.id} className="flex min-h-9 items-center gap-3 px-2">
                  <RowIcon>
                    <Icon name="folder" className="size-4" />
                  </RowIcon>
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground" title={project.name ?? project.worktree ?? project.id}>
                    {project.name ?? project.worktree ?? project.id}
                  </span>
                </div>
              ))}
            </div>
          </WelcomeSection>
        </div>

        <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
          <Link to="/connect" className="inline-flex min-h-8 items-center text-sm text-muted hover:text-foreground">
            Connect to a different server
          </Link>
          <Button variant="primary" onClick={() => void navigate({ to: "/" })}>
            Open rally
          </Button>
        </div>

        <p className="mt-auto pt-12 text-2xs leading-relaxed text-muted-foreground">
          Rally is self-hosted: this GUI talks only to the rally server you run or
          connect to, and collects no usage data.
        </p>
      </div>
    </main>
  );
}
