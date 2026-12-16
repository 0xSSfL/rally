/**
 * The single "Add project" dialog, owned by the shell so it can be opened from
 * the sidebar or the Projects page. Two tabs mirror the familiar picker flow:
 *
 *  - "Open existing": a searchable list of projects detected on disk (server)
 *    or saved in this app (local); picking one makes it the active project.
 *  - "Create new": a single-step folder form (path + name + optional git URL),
 *    with an optional native Browse… button that degrades to plain text.
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";

import {
  addProject,
  announceProjectsChanged,
  listLocalProjects,
  listProjects,
  OPEN_PROJECT_DIALOG_EVENT,
  pickFolder,
  PROJECTS_CHANGED_EVENT,
  setActiveProjectId,
  type LocalProject,
  type NewProject,
  type ProjectDialogMode,
} from "../lib/api";
import { Icon } from "./icons";
import { Button, TextInput } from "./ui";

/** Listen for shell/Projects-page requests to open the shared dialog. */
export function useProjectDialogRequest(): {
  request: ProjectDialogMode | null;
  dismiss: () => void;
} {
  const [request, setRequest] = useState<ProjectDialogMode | null>(null);
  useEffect(() => {
    const handler = (event: Event) => {
      setRequest((event as CustomEvent<ProjectDialogMode>).detail ?? "open");
    };
    window.addEventListener(OPEN_PROJECT_DIALOG_EVENT, handler);
    return () => window.removeEventListener(OPEN_PROJECT_DIALOG_EVENT, handler);
  }, []);
  const dismiss = useCallback(() => setRequest(null), []);
  return { request, dismiss };
}

/** Re-read projects/active id whenever the dialog changed storage. */
export function useProjectsChanged(listener: () => void): void {
  const current = useRef(listener);
  current.current = listener;
  useEffect(() => {
    const handler = () => current.current();
    window.addEventListener(PROJECTS_CHANGED_EVENT, handler);
    return () => window.removeEventListener(PROJECTS_CHANGED_EVENT, handler);
  }, []);
}

type Tab = "open" | "create";

interface ExistingItem {
  id: string;
  name: string;
  path: string;
  local: boolean;
  git?: string;
}

function folderName(value: string): string {
  const parts = value.trim().replace(/[\\/]+$/, "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? "";
}

export interface AddProjectDialogProps {
  request: ProjectDialogMode | null;
  onClose: () => void;
}

export default function AddProjectDialog({ request, onClose }: AddProjectDialogProps) {
  const open = request !== null;
  const [tab, setTab] = useState<Tab>("open");
  const [items, setItems] = useState<ExistingItem[]>([]);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [path, setPath] = useState("");
  const [name, setName] = useState("");
  const [nameEdited, setNameEdited] = useState(false);
  const [gitUrl, setGitUrl] = useState("");
  const [error, setError] = useState("");
  const [hint, setHint] = useState("");
  const [browsing, setBrowsing] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (request === null) return;
    setTab(request === "open" ? "open" : "create");
    setQuery("");
    setItems([]);
    setPath("");
    setName("");
    setNameEdited(false);
    setGitUrl("");
    setError("");
    setHint("");
    setNotice(null);
  }, [request]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  // Load detected projects whenever the picker tab is shown.
  useEffect(() => {
    if (!open || tab !== "open") return;
    let active = true;
    setLoading(true);
    void Promise.all([listProjects(), Promise.resolve(listLocalProjects())])
      .then(([server, local]) => {
        if (!active) return;
        const byPath = new Map<string, ExistingItem>();
        for (const project of [...server, ...local]) {
          const projectPath = project.worktree ?? project.id;
          const key = projectPath.replace(/[\\/]+$/, "").toLowerCase();
          if (byPath.has(key)) continue;
          const isLocal = (project as LocalProject).local === true;
          const git = isLocal ? (project as LocalProject).git : undefined;
          byPath.set(key, {
            id: project.id,
            name: project.name ?? folderName(projectPath) ?? projectPath,
            path: projectPath,
            local: isLocal,
            ...(git ? { git } : {}),
          });
        }
        setItems([...byPath.values()]);
      })
      .catch(() => {
        if (active) setItems([]);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [open, tab]);

  const openExisting = async (item: ExistingItem) => {
    if (busyId || submitting) return;
    setBusyId(item.id);
    setNotice(null);
    try {
      if (!item.local) {
        await addProject({
          name: item.name,
          path: item.path,
          ...(item.git ? { git: item.git } : {}),
        });
        announceProjectsChanged();
      }
      setActiveProjectId(item.id);
      onClose();
      setNotice(`Opened ${item.name}`);
    } catch (cause) {
      setNotice(`Could not open project: ${cause instanceof Error ? cause.message : String(cause)}`);
    } finally {
      setBusyId(null);
    }
  };

  const changePath = (value: string) => {
    setPath(value);
    setError("");
    if (!nameEdited) setName(folderName(value));
  };

  const browse = async () => {
    setBrowsing(true);
    setHint("");
    try {
      const folder = await pickFolder();
      if (folder) changePath(folder);
      else setHint("Folder picker unavailable — paste the absolute path above.");
    } finally {
      setBrowsing(false);
    }
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const cleanPath = path.trim();
    const cleanName = name.trim();
    const cleanGit = gitUrl.trim();
    if (!cleanPath) {
      setError("Enter the full path to the project folder.");
      return;
    }
    if (!cleanName) {
      setError("Enter a project name.");
      return;
    }
    setError("");
    setSubmitting(true);
    setNotice(null);
    const input: NewProject = {
      name: cleanName,
      path: cleanPath,
      ...(cleanGit ? { git: cleanGit } : {}),
    };
    void (async () => {
      try {
        const result = await addProject(input);
        setActiveProjectId(result.project.id);
        announceProjectsChanged();
        onClose();
        setNotice(
          result.source === "local"
            ? `“${cleanName}” saved locally — this server version has no project-create endpoint.`
            : `Opened ${cleanName}`,
        );
      } catch (cause) {
        setNotice(`Could not add project: ${cause instanceof Error ? cause.message : String(cause)}`);
      } finally {
        setSubmitting(false);
      }
    })();
  };

  const needle = query.trim().toLowerCase();
  const visible = needle.length === 0
    ? items
    : items.filter((item) => `${item.name}\n${item.path}`.toLowerCase().includes(needle));

  return (
    <>
      {open && (
        <div className="fixed inset-0 z-50">
          <div
            aria-hidden="true"
            className="absolute inset-0 bg-black/60 backdrop-blur-sm"
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) onClose();
            }}
          />
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
            <div
              role="dialog"
              aria-modal="true"
              aria-label="Add project"
              className="pointer-events-auto flex max-h-[85vh] w-full max-w-md flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl"
            >
              <header className="shrink-0 border-b border-border px-5 pt-4">
                <h2 className="text-base font-semibold text-foreground">Add project</h2>
                <p className="mt-1 pb-3 text-sm text-muted">
                  {tab === "open"
                    ? "Choose a project detected on this machine."
                    : "Open a folder on this machine as a rally project."}
                </p>
                <div role="tablist" aria-label="Project source" className="flex gap-1 pb-3">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={tab === "open"}
                    onClick={() => setTab("open")}
                    className={`h-7 rounded-md px-2.5 text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                      tab === "open"
                        ? "bg-accent/15 text-accent"
                        : "text-muted hover:bg-surface hover:text-foreground"
                    }`}
                  >
                    Open existing
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={tab === "create"}
                    onClick={() => setTab("create")}
                    className={`h-7 rounded-md px-2.5 text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                      tab === "create"
                        ? "bg-accent/15 text-accent"
                        : "text-muted hover:bg-surface hover:text-foreground"
                    }`}
                  >
                    Create new
                  </button>
                </div>
              </header>

              {tab === "open" ? (
                <>
                  <div className="flex items-center gap-2 border-b border-border px-4 py-3">
                    <Icon name="search" className="size-4 shrink-0 text-muted" />
                    <input
                      autoFocus
                      type="search"
                      value={query}
                      onChange={(event) => setQuery(event.target.value)}
                      placeholder="Search projects…"
                      aria-label="Search projects"
                      autoComplete="off"
                      spellCheck={false}
                      maxLength={200}
                      className="h-6 min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted"
                    />
                  </div>
                  <div role="listbox" aria-label="Projects" className="min-h-0 flex-1 overflow-y-auto p-2">
                    {loading && items.length === 0 ? (
                      <p className="px-2 py-6 text-center text-sm text-muted">Detecting projects…</p>
                    ) : visible.length === 0 ? (
                      <p className="px-2 py-6 text-center text-sm text-muted">
                        {items.length === 0 ? "No projects yet." : "No matching projects."}
                      </p>
                    ) : (
                      visible.map((item) => (
                        <button
                          key={item.id}
                          type="button"
                          role="option"
                          aria-selected={false}
                          aria-label={`${item.name} — ${item.path}`}
                          disabled={busyId !== null}
                          onClick={() => void openExisting(item)}
                          className="flex w-full items-center gap-2.5 rounded-md px-2 py-2 text-left outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
                        >
                          <Icon name="folder" className="size-4 shrink-0 text-muted" />
                          <span className="min-w-0 flex-1">
                            <span className="flex items-center gap-2">
                              <span className="truncate text-sm text-foreground">{item.name}</span>
                              {item.local && (
                                <span className="rounded border border-border px-1 py-0.5 text-3xs text-muted">
                                  local
                                </span>
                              )}
                            </span>
                            <span className="block truncate text-11 text-muted" title={item.path}>
                              {item.path}
                            </span>
                          </span>
                          {busyId === item.id ? (
                            <span className="shrink-0 text-11 text-muted">Opening…</span>
                          ) : (
                            <Icon name="chevronRight" className="size-4 shrink-0 text-muted" />
                          )}
                        </button>
                      ))
                    )}
                  </div>
                  <footer className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
                    <Button
                      variant="ghost"
                      onClick={() => setTab("create")}
                      className="text-accent"
                    >
                      <Icon name="plus" className="size-4" />
                      Create new…
                    </Button>
                    <Button variant="secondary" onClick={onClose}>
                      Cancel
                    </Button>
                  </footer>
                </>
              ) : (
                <form onSubmit={submit} className="flex min-h-0 flex-col">
                  <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Project folder
                      </span>
                      <TextInput
                        autoFocus
                        value={path}
                        onChange={(event) => changePath(event.target.value)}
                        placeholder="/home/you/projects/my-app"
                        autoComplete="off"
                        spellCheck={false}
                        required
                      />
                      <span className="mt-1.5 block text-xs leading-relaxed text-muted">
                        Enter the full path, or choose Browse… to pick a folder. Folder picking is
                        optional — typing the path works in every build.
                      </span>
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Project name
                      </span>
                      <TextInput
                        value={name}
                        onChange={(event) => {
                          setNameEdited(true);
                          setName(event.target.value);
                        }}
                        placeholder="my-app"
                        autoComplete="off"
                        required
                      />
                      <span className="mt-1.5 block text-xs text-muted">
                        Filled in from the folder; change it if you like.
                      </span>
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Git URL <span className="font-normal text-muted">(optional)</span>
                      </span>
                      <TextInput
                        value={gitUrl}
                        onChange={(event) => setGitUrl(event.target.value)}
                        placeholder="https://github.com/you/my-app.git"
                        autoComplete="off"
                        spellCheck={false}
                      />
                    </label>

                    {error && (
                      <p role="alert" className="text-xs text-danger">
                        {error}
                      </p>
                    )}
                    {hint && (
                      <p role="status" className="text-xs text-muted">
                        {hint}
                      </p>
                    )}
                  </div>
                  <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-border px-5 py-3">
                    <Button variant="secondary" onClick={() => void browse()} disabled={browsing}>
                      <Icon name="folder" className="size-4 text-muted" />
                      {browsing ? "Browsing…" : "Browse…"}
                    </Button>
                    <Button variant="ghost" onClick={onClose}>
                      Cancel
                    </Button>
                    <Button variant="primary" type="submit" disabled={submitting}>
                      {submitting ? "Working…" : "Open project"}
                    </Button>
                  </footer>
                </form>
              )}
            </div>
          </div>
        </div>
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
    </>
  );
}
