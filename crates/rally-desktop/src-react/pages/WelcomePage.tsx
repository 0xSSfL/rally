import { Link, useNavigate } from "@tanstack/react-router";
import { useMemo, useState, type ReactNode } from "react";

import { Icon } from "../components/icons";
import { Button, Checkbox } from "../components/ui";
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

export default function WelcomePage() {
  const navigate = useNavigate();
  const { data: agents, loading: agentsLoading } = useRemote(listAgents, [], []);
  const { data: projects, loading: projectsLoading } = useRemote(listProjects, [], []);
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [status, setStatus] = useState("");

  const allKeys = useMemo(() => projects.map((project) => project.id), [projects]);
  const allSelected = allKeys.length > 0 && selected.size === allKeys.length;

  const toggle = (id: string) => {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const finish = () => {
    setStatus(
      selected.size > 0
        ? `Importing ${selected.size} project${selected.size === 1 ? "" : "s"}…`
        : "Rally is ready.",
    );
    void navigate({ to: "/" });
  };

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
                    <span className="block truncate text-sm font-medium text-foreground">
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
              <Link
                to="/settings/$section"
                params={{ section: "providers" }}
                className="text-sm text-muted hover:text-foreground"
              >
                Set up an agent
              </Link>
            </div>
          </WelcomeSection>

          <WelcomeSection title="Projects">
            <div className="flex min-h-10 items-center gap-3 py-1">
              <label className="flex min-w-0 flex-1 items-center gap-3">
                <RowIcon>
                  <Checkbox
                    checked={allSelected}
                    disabled={projectsLoading || allKeys.length === 0}
                    onChange={(checked) => setSelected(checked ? new Set(allKeys) : new Set())}
                    label="Import all projects"
                  />
                </RowIcon>
                <span className="min-w-0 flex-1">
                  <span className="block text-sm font-medium text-foreground">
                    Import projects and their threads
                  </span>
                  <span className="block text-sm text-muted">
                    {projectsLoading ? "Looking for projects…" : `${projects.length} found`}
                  </span>
                </span>
              </label>
            </div>
            <div className="flex items-center justify-between gap-3 px-2 text-sm text-muted">
              <span>
                {selected.size} of {projects.length} selected
              </span>
              <div className="flex items-center gap-1">
                <Button variant="ghost" size="xs" onClick={() => setSelected(new Set(allKeys))}>
                  Select all
                </Button>
                <Button variant="ghost" size="xs" onClick={() => setSelected(new Set())}>
                  Select none
                </Button>
              </div>
            </div>
            <div className="mt-2 space-y-0.5">
              {projects.map((project) => (
                <label key={project.id} className="flex min-h-9 items-center gap-3 px-2">
                  <Checkbox
                    checked={selected.has(project.id)}
                    onChange={() => toggle(project.id)}
                    label={project.name ?? project.worktree ?? project.id}
                  />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">
                    {project.name ?? project.worktree ?? project.id}
                  </span>
                </label>
              ))}
              {projects.length === 0 && !projectsLoading && (
                <p className="px-8 text-sm text-muted">No projects were found.</p>
              )}
            </div>
          </WelcomeSection>
        </div>

        <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
          <Button variant="ghost" onClick={() => void navigate({ to: "/" })}>
            Start without an agent
          </Button>
          <Button variant="primary" onClick={finish}>
            {selected.size > 0
              ? `Import ${selected.size} project${selected.size === 1 ? "" : "s"} and start`
              : "Start"}
          </Button>
        </div>
        {status && <p className="mt-3 text-sm text-muted">{status}</p>}

        <p className="mt-auto pt-12 text-2xs leading-relaxed text-muted-foreground/70">
          Rally GUI collects anonymous usage data to improve the app. To opt out, see the{" "}
          <a
            className="underline decoration-current/40 underline-offset-2 hover:text-muted-foreground"
            href="https://rally.codes/privacy-policy"
            target="_blank"
            rel="noreferrer noopener"
          >
            privacy policy
          </a>
          .
        </p>
      </div>
    </main>
  );
}
