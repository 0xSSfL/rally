import { Link, useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";

import { Icon } from "../components/icons";
import { Button } from "../components/ui";
import { listAgents, listProjects } from "../lib/api";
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
  const { data: agents, loading: agentsLoading } = useRemote(listAgents, [], []);
  const { data: projects, loading: projectsLoading, error: projectsError } = useRemote(listProjects, [], []);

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
              <p className="text-sm leading-10 text-muted">Checking for agents…</p>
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
                  <span className="inline-flex items-center gap-1.5 text-sm font-medium text-muted">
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
              <Link to="/connect-agent" className="text-sm text-muted hover:text-foreground">
                See available agents
              </Link>
            </div>
          </WelcomeSection>

          <WelcomeSection title="Projects">
            <p className="text-sm leading-10 text-muted">
              {projectsLoading
                ? "Looking for projects…"
                : projectsError
                  ? `Could not load projects from the server: ${projectsError}`
                  : projects.length === 0
                    ? "No projects registered on the server yet."
                    : `${projects.length} project${projects.length === 1 ? "" : "s"} already known to your server:`}
            </p>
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
          <Link to="/connect" className="text-sm text-muted hover:text-foreground">
            Connect to a different server
          </Link>
          <Button variant="primary" onClick={() => void navigate({ to: "/" })}>
            Open rally
          </Button>
        </div>

        <p className="mt-auto pt-12 text-2xs leading-relaxed text-muted-foreground/70">
          Rally is self-hosted: this GUI talks only to the rally server you run or
          connect to, and collects no usage data.
        </p>
      </div>
    </main>
  );
}
