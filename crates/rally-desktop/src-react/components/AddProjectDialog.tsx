/**
 * The single "Add project" dialog, owned by the shell so it can be opened from
 * the sidebar or the Projects page. Three tabs, each honest about what it does:
 *
 *  - "Open existing": projects the server knows (plus legacy local entries).
 *    Clicking a server project only selects it — no re-post. Clicking a legacy
 *    local entry registers it with the server first (migrate-on-open) and
 *    drops the local copy; a failure stays inline and nothing is selected.
 *  - "Add existing folder": register a folder that already exists on disk
 *    (`POST /api/rally/project`, mode "existing"), optionally `git init`-ing it.
 *  - "Create new project": name + parent folder, creating the folder (mode
 *    "create"), optionally `git init`-ing it or cloning a git URL into it.
 *
 * Failures are inline errors with the server's message; there is no silent
 * localStorage fallback. While a request is in flight the dialog cannot be
 * closed (a clone must not be orphaned behind a dismissed form).
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";

import {
  addProjectInEnvironment,
  announceProjectsChanged,
  dedupeProjects,
  errorMessage,
  isAbsolutePath,
  listEnvironments,
  listLocalProjects,
  listProjects,
  migrateLocalProject,
  OPEN_PROJECT_DIALOG_EVENT,
  pickFolder,
  projectName,
  PROJECTS_CHANGED_EVENT,
  setActiveProjectId,
  validateProjectInput,
  type EnvironmentInfo,
  type LocalProject,
  type ProjectDialogMode,
  type ProjectInfo,
} from "../lib/api";
import {
  canCreateProjectIn,
  environmentStatusLabel,
  selectedEnvironment,
} from "../lib/environments";
import { useFocusTrap } from "../lib/useFocusTrap";
import { Icon } from "./icons";
import { Button, Select, TextInput } from "./ui";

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

type Tab = ProjectDialogMode;

interface ExistingItem {
  id: string;
  name: string;
  path: string;
  local: boolean;
  localProject?: LocalProject;
}

/** Join a parent folder and a single folder name, keeping the parent's separator style. */
export function joinProjectPath(parent: string, folder: string): string {
  const base = parent.trim().replace(/[\\/]+$/, "");
  const separator = base.includes("\\") && !base.includes("/") ? "\\" : "/";
  return base ? `${base}${separator}${folder.trim()}` : folder.trim();
}

/** Folder name derived from a project name: "My App!" → "my-app". */
export function folderSlug(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

export interface AddProjectDialogProps {
  request: ProjectDialogMode | null;
  onClose: () => void;
}

export default function AddProjectDialog({ request, onClose }: AddProjectDialogProps) {
  const open = request !== null;
  const dialogRef = useFocusTrap<HTMLDivElement>(open);
  const [tab, setTab] = useState<Tab>("open");
  const [items, setItems] = useState<ExistingItem[]>([]);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [openError, setOpenError] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  // Environments: this PC is control (config/providers); the chosen
  // environment is where the workspace, project row and sessions live.
  const [environments, setEnvironments] = useState<EnvironmentInfo[]>([]);
  const [environmentId, setEnvironmentId] = useState("local");
  const [hint, setHint] = useState("");

  // Add-existing-folder form.
  const [addPath, setAddPath] = useState("");
  const [addName, setAddName] = useState("");
  const [addGitInit, setAddGitInit] = useState(false);
  const [addError, setAddError] = useState("");

  // Create-new-project form.
  const [createName, setCreateName] = useState("");
  const [parentPath, setParentPath] = useState("");
  const [folder, setFolder] = useState("");
  const [folderEdited, setFolderEdited] = useState(false);
  const [createGitInit, setCreateGitInit] = useState(true);
  const [gitUrl, setGitUrl] = useState("");
  const [createError, setCreateError] = useState("");

  const busy = submitting || busyId !== null || browsing;
  const busyRef = useRef(busy);
  busyRef.current = busy;

  const close = useCallback(() => {
    if (!busyRef.current) onClose();
  }, [onClose]);

  useEffect(() => {
    if (request === null) return;
    setTab(request);
    setQuery("");
    setItems([]);
    setLoadError("");
    setOpenError("");
    setHint("");
    setNotice(null);
    setAddPath("");
    setAddName("");
    setAddGitInit(false);
    setAddError("");
    setCreateName("");
    setParentPath("");
    setFolder("");
    setFolderEdited(false);
    setCreateGitInit(true);
    setGitUrl("");
    setCreateError("");
    setEnvironmentId(selectedEnvironment().id);
  }, [request]);

  useEffect(() => {
    if (!open) return;
    let live = true;
    listEnvironments()
      .then((rows) => {
        if (!live) return;
        setEnvironments(rows);
        setEnvironmentId((current) =>
          rows.some((row) => row.id === current) ? current : "local",
        );
      })
      .catch(() => {
        if (live) setEnvironments([]);
      });
    return () => {
      live = false;
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  // Load server + legacy local projects whenever the picker tab is shown. A
  // server failure is shown as an error (with local entries still listed),
  // never as an empty list.
  const loadItems = useCallback(async () => {
    setLoading(true);
    setLoadError("");
    const local = listLocalProjects();
    try {
      const server = await listProjects();
      const merged = dedupeProjects([...server, ...local]);
      setItems(
        merged.map((project) => {
          const path = project.worktree ?? project.canonical ?? project.id;
          const localProject = (project as LocalProject).local === true
            ? (project as LocalProject)
            : undefined;
          return {
            id: project.id,
            name: project.name ?? projectName(path) ?? path,
            path,
            local: localProject !== undefined,
            ...(localProject ? { localProject } : {}),
          };
        }),
      );
    } catch (cause) {
      setLoadError(`Could not load projects from the server: ${errorMessage(cause)}`);
      setItems(
        local.map((project) => ({
          id: project.id,
          name: project.name,
          path: project.worktree,
          local: true,
          localProject: project,
        })),
      );
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (open && tab === "open") void loadItems();
  }, [open, tab, loadItems]);

  const environment: EnvironmentInfo =
    environments.find((row) => row.id === environmentId) ??
    ({ id: "local", name: "Local", kind: "local", status: "connected" } as EnvironmentInfo);
  const environmentBlocked = !canCreateProjectIn(environment);

  const finishWithProject = (project: ProjectInfo, message: string) => {
    const directory = project.directory ?? project.worktree ?? project.canonical;
    setActiveProjectId(project.id, directory);
    announceProjectsChanged();
    onClose();
    setNotice(message);
  };

  const openExisting = async (item: ExistingItem) => {
    if (busy) return;
    setOpenError("");
    if (!item.local || !item.localProject) {
      // Server project: select only. No POST, no duplicate local entry.
      setActiveProjectId(item.id, item.path);
      onClose();
      setNotice(`Opened ${item.name}`);
      return;
    }
    // Legacy local entry: register it with the server, then select the
    // server row. On failure the local entry stays and nothing is selected.
    setBusyId(item.id);
    try {
      const project = await migrateLocalProject(item.localProject);
      finishWithProject(
        project,
        project.alreadyExists
          ? `“${item.name}” was already on the server — opened it and removed the local copy.`
          : `Registered “${item.name}” with the server and opened it.`,
      );
    } catch (cause) {
      setOpenError(`Could not register “${item.name}”: ${errorMessage(cause)}`);
    } finally {
      setBusyId(null);
    }
  };

  const browse = async (apply: (folder: string) => void) => {
    if (busy) return;
    setBrowsing(true);
    setHint("");
    try {
      const picked = await pickFolder();
      if (picked) apply(picked);
      else setHint("No folder chosen — type the absolute path instead.");
    } finally {
      setBrowsing(false);
    }
  };

  const submitAdd = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const input = {
      name: addName.trim() || undefined,
      path: addPath.trim(),
      mode: "existing" as const,
      gitInit: addGitInit,
    };
    const problem = validateProjectInput(input);
    if (problem) {
      setAddError(problem);
      return;
    }
    setAddError("");
    setSubmitting(true);
    try {
      const { project } = await addProjectInEnvironment(environment, input);
      const label = project.name ?? input.name ?? projectName(input.path) ?? input.path;
      if (environment.kind !== "local") {
        onClose();
        setNotice(
          `Added “${label}” in ${environment.name} — its workspace and sessions live there. Providers stay on this PC (control).`,
        );
        return;
      }
      finishWithProject(
        project,
        project.alreadyExists
          ? `“${label}” is already in your projects — opened it.`
          : `Added “${label}”.`,
      );
    } catch (cause) {
      setAddError(errorMessage(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const createPath = joinProjectPath(parentPath, folder);
  const submitCreate = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const name = createName.trim();
    if (!name) {
      setCreateError("Enter a project name.");
      return;
    }
    if (!parentPath.trim()) {
      setCreateError("Enter the parent folder the project will be created in.");
      return;
    }
    if (!isAbsolutePath(parentPath)) {
      setCreateError(`Parent folder must be an absolute path (starting with /), not “${parentPath.trim()}”.`);
      return;
    }
    if (!folder.trim() || /[\\/]/.test(folder.trim()) || folder.trim() === "." || folder.trim() === "..") {
      setCreateError("Folder name must be a single folder name, without slashes.");
      return;
    }
    const input = {
      name,
      path: createPath,
      mode: "create" as const,
      gitInit: gitUrl.trim() ? false : createGitInit,
      gitUrl: gitUrl.trim() || undefined,
    };
    const problem = validateProjectInput(input);
    if (problem) {
      setCreateError(problem);
      return;
    }
    setCreateError("");
    setSubmitting(true);
    try {
      const { project } = await addProjectInEnvironment(environment, input);
      if (environment.kind !== "local") {
        onClose();
        setNotice(
          `Created “${name}” in ${environment.name} at ${createPath} — its workspace and sessions live there. Providers stay on this PC (control).`,
        );
        return;
      }
      finishWithProject(
        project,
        project.alreadyExists
          ? `“${name}” is already in your projects — opened it.`
          : input.gitUrl
            ? `Cloned into ${createPath} and opened “${name}”.`
            : project.directoryExisted
              ? `The folder already existed — opened it as “${name}”.`
              : `Created “${name}” at ${createPath}.`,
      );
    } catch (cause) {
      setCreateError(errorMessage(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const needle = query.trim().toLowerCase();
  const visible = needle.length === 0
    ? items
    : items.filter((item) => `${item.name}\n${item.path}`.toLowerCase().includes(needle));

  const tabButton = (value: Tab, label: string) => (
    <button
      type="button"
      role="tab"
      aria-selected={tab === value}
      disabled={busy}
      onClick={() => setTab(value)}
      className={`h-7 rounded-md px-2.5 text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50 ${
        tab === value
          ? "bg-accent/15 text-accent"
          : "text-muted hover:bg-surface hover:text-foreground"
      }`}
    >
      {label}
    </button>
  );

  const gitInitToggle = (
    checked: boolean,
    onChange: (value: boolean) => void,
    disabled = false,
  ) => (
    <label className="flex items-start gap-2 text-sm text-foreground">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled || busy}
        onChange={(event) => onChange(event.target.checked)}
        className="mt-0.5 size-4 shrink-0 accent-[var(--color-accent,currentColor)]"
      />
      <span>
        Initialise a git repository
        <span className="block text-xs text-muted">
          Runs <code>git init</code> in the folder. Nothing is committed.
        </span>
      </span>
    </label>
  );

  const environmentSelector = (
    <label className="block">
      <span className="mb-1.5 block text-sm font-medium text-foreground">
        Environment — where the workspace lives
      </span>
      <Select
        value={environmentId}
        disabled={busy}
        onChange={(event) => setEnvironmentId(event.currentTarget.value)}
        aria-label="Environment"
        className="w-full"
      >
        <option value="local">Local — workspace on this PC (control)</option>
        {environments
          .filter((row) => row.kind !== "local")
          .map((row) => (
            <option key={row.id} value={row.id}>
              {row.name} — {environmentStatusLabel(row.status)} · workspace on {row.name}
              {canCreateProjectIn(row) ? "" : " · creation not available yet"}
            </option>
          ))}
      </Select>
      <span className="mt-1.5 block text-xs leading-relaxed text-muted">
        {environment.kind === "local"
          ? "Files, sessions and execution stay on this PC, where providers are configured."
          : environmentBlocked
            ? `“${environment.name}” is reached over ${environment.kind === "ssh" ? "SSH" : "the Connect relay"} and this client cannot create projects there yet — add it as a server-URL environment (rally serve on that machine) to create projects in its workspace. Nothing is created locally instead.`
            : `The folder, project and its sessions will live on ${environment.name}. Providers and credentials stay on this PC (control) — the path below is on ${environment.name}, not here.`}
      </span>
    </label>
  );

  return (
    <>
      {open && (
        <div className="fixed inset-0 z-50">
          <div
            aria-hidden="true"
            className="absolute inset-0 bg-black/60 backdrop-blur-sm"
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) close();
            }}
          />
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
            <div
              ref={dialogRef}
              tabIndex={-1}
              role="dialog"
              aria-modal="true"
              aria-label={tab === "create" ? "Create project" : tab === "add" ? "Add project" : "Open project"}
              className="pointer-events-auto flex max-h-[85vh] w-full max-w-md flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl"
            >
              <header className="shrink-0 border-b border-border px-5 pt-4">
                <h2 className="text-base font-semibold text-foreground">{tab === "create" ? "Create project" : tab === "add" ? "Add project" : "Open project"}</h2>
                <p className="mt-1 pb-3 text-sm text-muted">
                  {tab === "open"
                    ? "Choose a project rally already knows."
                    : tab === "add"
                      ? "Register a folder that already exists in the chosen environment."
                      : "Create a new project folder in the chosen environment."}
                </p>
                <div role="tablist" aria-label="Project source" className="flex flex-wrap gap-1 pb-3">
                  {tabButton("open", "Open existing")}
                  {tabButton("add", "Add existing folder")}
                  {tabButton("create", "Create new project")}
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
                  {(loadError || openError) && (
                    <div className="border-b border-border px-4 py-2">
                      {loadError && (
                        <p role="alert" className="flex items-center gap-2 text-xs text-danger">
                          <span className="min-w-0 flex-1">{loadError}</span>
                          <Button size="xs" variant="secondary" onClick={() => void loadItems()} disabled={loading}>
                            Retry
                          </Button>
                        </p>
                      )}
                      {openError && (
                        <p role="alert" className="text-xs text-danger">
                          {openError}
                        </p>
                      )}
                    </div>
                  )}
                  <div role="listbox" aria-label="Projects" className="min-h-0 flex-1 overflow-y-auto p-2">
                    {loading && items.length === 0 ? (
                      <p className="px-2 py-6 text-center text-sm text-muted">Loading projects…</p>
                    ) : visible.length === 0 ? (
                      <p className="px-2 py-6 text-center text-sm text-muted">
                        {loadError
                          ? "Server projects could not be loaded."
                          : items.length === 0
                            ? "No projects yet. Add an existing folder or create a new project."
                            : "No matching projects."}
                      </p>
                    ) : (
                      visible.map((item) => (
                        <button
                          key={item.id}
                          type="button"
                          role="option"
                          aria-selected={false}
                          aria-label={`${item.name} — ${item.path}`}
                          disabled={busy}
                          onClick={() => void openExisting(item)}
                          className="flex w-full items-center gap-2.5 rounded-md px-2 py-2 text-left outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
                        >
                          <Icon name="folder" className="size-4 shrink-0 text-muted" />
                          <span className="min-w-0 flex-1">
                            <span className="flex items-center gap-2">
                              <span className="truncate text-sm text-foreground">{item.name}</span>
                              {item.local && (
                                <span className="rounded border border-border px-1 py-0.5 text-3xs text-muted">
                                  local — registers on open
                                </span>
                              )}
                            </span>
                            <span className="block truncate text-11 text-muted" title={item.path}>
                              {item.path}
                            </span>
                          </span>
                          {busyId === item.id ? (
                            <span className="shrink-0 text-11 text-muted">Registering…</span>
                          ) : (
                            <Icon name="chevronRight" className="size-4 shrink-0 text-muted" />
                          )}
                        </button>
                      ))
                    )}
                  </div>
                  <footer className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
                    <Button variant="ghost" onClick={() => setTab("add")} disabled={busy} className="text-accent">
                      <Icon name="plus" className="size-4" />
                      Add a folder…
                    </Button>
                    <Button variant="secondary" onClick={close} disabled={busy}>
                      {busy ? "Working…" : "Cancel"}
                    </Button>
                  </footer>
                </>
              ) : tab === "add" ? (
                <form onSubmit={(event) => void submitAdd(event)} className="flex min-h-0 flex-col">
                  <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
                    {environmentSelector}
                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Project folder
                      </span>
                      <span className="flex gap-2">
                        <TextInput
                          autoFocus
                          value={addPath}
                          disabled={busy}
                          onChange={(event) => {
                            setAddPath(event.target.value);
                            setAddError("");
                          }}
                          placeholder="/home/you/projects/my-app"
                          autoComplete="off"
                          spellCheck={false}
                          className="min-w-0 flex-1"
                        />
                        <Button
                          variant="secondary"
                          disabled={busy || environment.kind !== "local"}
                          title={
                            environment.kind !== "local"
                              ? `The folder is on ${environment.name}; type its path there`
                              : undefined
                          }
                          onClick={() =>
                            void browse((picked) => {
                              setAddPath(picked);
                            })
                          }
                        >
                          <Icon name="folder" className="size-4 text-muted" />
                          {browsing ? "Browsing…" : "Browse…"}
                        </Button>
                      </span>
                      <span className="mt-1.5 block text-xs leading-relaxed text-muted">
                        The full path to a folder that already exists. It is registered with the
                        rally server; nothing in the folder is changed unless you initialise git.
                      </span>
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Project name <span className="font-normal text-muted">(optional)</span>
                      </span>
                      <TextInput
                        value={addName}
                        disabled={busy}
                        onChange={(event) => setAddName(event.target.value)}
                        placeholder={projectName(addPath) ?? "my-app"}
                        autoComplete="off"
                        className="w-full"
                      />
                      <span className="mt-1.5 block text-xs text-muted">
                        Saved on the server. Leave blank to keep the name the project already
                        has, or use the folder name for a new one.
                      </span>
                    </label>

                    {gitInitToggle(addGitInit, setAddGitInit)}

                    {addError && (
                      <p role="alert" className="text-xs text-danger">
                        {addError}
                      </p>
                    )}
                    {hint && (
                      <p role="status" className="text-xs text-muted">
                        {hint}
                      </p>
                    )}
                  </div>
                  <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-border px-5 py-3">
                    <Button variant="ghost" onClick={close} disabled={busy}>
                      Cancel
                    </Button>
                    <Button variant="primary" type="submit" disabled={busy || environmentBlocked}>
                      {submitting ? "Adding…" : "Add project"}
                    </Button>
                  </footer>
                </form>
              ) : (
                <form onSubmit={(event) => void submitCreate(event)} className="flex min-h-0 flex-col">
                  <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
                    {environmentSelector}
                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Project name
                      </span>
                      <TextInput
                        autoFocus
                        value={createName}
                        disabled={busy}
                        onChange={(event) => {
                          setCreateName(event.target.value);
                          setCreateError("");
                          if (!folderEdited) setFolder(folderSlug(event.target.value));
                        }}
                        placeholder="My App"
                        autoComplete="off"
                        className="w-full"
                      />
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Parent folder
                      </span>
                      <span className="flex gap-2">
                        <TextInput
                          value={parentPath}
                          disabled={busy}
                          onChange={(event) => {
                            setParentPath(event.target.value);
                            setCreateError("");
                          }}
                          placeholder="/home/you/projects"
                          autoComplete="off"
                          spellCheck={false}
                          className="min-w-0 flex-1"
                        />
                        <Button
                          variant="secondary"
                          disabled={busy || environment.kind !== "local"}
                          title={
                            environment.kind !== "local"
                              ? `The folder is on ${environment.name}; type its path there`
                              : undefined
                          }
                          onClick={() => void browse(setParentPath)}
                        >
                          <Icon name="folder" className="size-4 text-muted" />
                          {browsing ? "Browsing…" : "Browse…"}
                        </Button>
                      </span>
                      <span className="mt-1.5 block text-xs text-muted">
                        Must already exist; the project folder is created inside it.
                      </span>
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Folder name
                      </span>
                      <TextInput
                        value={folder}
                        disabled={busy}
                        onChange={(event) => {
                          setFolderEdited(true);
                          setFolder(event.target.value);
                          setCreateError("");
                        }}
                        placeholder="my-app"
                        autoComplete="off"
                        spellCheck={false}
                        className="w-full"
                      />
                      {parentPath.trim() && folder.trim() && (
                        <span className="mt-1.5 block truncate text-xs text-muted" title={createPath}>
                          Creates <code>{createPath}</code>
                        </span>
                      )}
                    </label>

                    <label className="block">
                      <span className="mb-1.5 block text-sm font-medium text-foreground">
                        Clone a git repository <span className="font-normal text-muted">(optional)</span>
                      </span>
                      <TextInput
                        value={gitUrl}
                        disabled={busy}
                        onChange={(event) => {
                          setGitUrl(event.target.value);
                          setCreateError("");
                        }}
                        placeholder="https://github.com/you/my-app.git"
                        autoComplete="off"
                        spellCheck={false}
                        className="w-full"
                      />
                      <span className="mt-1.5 block text-xs text-muted">
                        Clones into the new folder instead of creating an empty one. https://,
                        ssh:// or git:// URLs.
                      </span>
                    </label>

                    {gitInitToggle(
                      gitUrl.trim() ? false : createGitInit,
                      setCreateGitInit,
                      gitUrl.trim().length > 0,
                    )}

                    <div className="rounded-lg border border-border bg-surface/60 px-3 py-2.5">
                      <p className="text-sm font-medium text-foreground">Memory</p>
                      <p className="mt-0.5 text-xs leading-relaxed text-muted">
                        Default — your Rally memory settings apply to this project.
                        Project-only memory is not available yet, so there is no
                        separate memory scope to choose here.
                      </p>
                    </div>
                    {createError && (
                      <p role="alert" className="text-xs text-danger">
                        {createError}
                      </p>
                    )}
                    {hint && (
                      <p role="status" className="text-xs text-muted">
                        {hint}
                      </p>
                    )}
                    {submitting && (
                      <p role="status" className="text-xs text-muted">
                        {gitUrl.trim() ? "Cloning…" : "Creating…"} This dialog stays open until it finishes.
                      </p>
                    )}
                  </div>
                  <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-border px-5 py-3">
                    <Button variant="ghost" onClick={close} disabled={busy}>
                      Cancel
                    </Button>
                    <Button variant="primary" type="submit" disabled={busy || environmentBlocked}>
                      {submitting
                        ? gitUrl.trim()
                          ? "Cloning…"
                          : "Creating…"
                        : gitUrl.trim()
                          ? "Clone project"
                          : "Create project"}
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
