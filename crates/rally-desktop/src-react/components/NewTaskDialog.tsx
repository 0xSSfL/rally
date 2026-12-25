/**
 * "New task" dialog: an optional title, agent/model pickers and a first
 * prompt. The sidebar hosts it once; the sidebar buttons and the command
 * palette open it through a small window-event bus (the same pattern as the
 * project dialog), so no state library is needed.
 */
import { useNavigate } from "@tanstack/react-router";
import {
  useCallback,
  useEffect,
  useState,
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

import {
  activeProjectDirectory,
  activeProjectLocation,
  createSession,
  errorMessage,
  getActiveProjectId,
  listAgents,
  listModels,
  sendPrompt,
  type ModelRef,
} from "../lib/api";
import { useRemote } from "../lib/hooks";
import { getPrefs } from "../lib/prefs";
import { Icon } from "./icons";
import { Button, Kbd, Select, TextInput } from "./ui";

export const OPEN_NEW_TASK_EVENT = "rally:open-new-task";

/** Ask the shell to open the New task dialog from anywhere in the window. */
export function openNewTaskDialog(): void {
  window.dispatchEvent(new Event(OPEN_NEW_TASK_EVENT));
}

/** Listen for those requests; the host renders the dialog while `open`. */
export function useNewTaskDialogRequest(): { open: boolean; dismiss: () => void } {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const handler = () => setOpen(true);
    window.addEventListener(OPEN_NEW_TASK_EVENT, handler);
    return () => window.removeEventListener(OPEN_NEW_TASK_EVENT, handler);
  }, []);
  const dismiss = useCallback(() => setOpen(false), []);
  return { open, dismiss };
}

export interface NewTaskDialogProps {
  onClose: () => void;
}

export default function NewTaskDialog({ onClose }: NewTaskDialogProps) {
  const navigate = useNavigate();
  const { data: agents, loading: agentsLoading } = useRemote(listAgents, [], []);
  const { data: models, loading: modelsLoading } = useRemote(listModels, [], []);

  const [title, setTitle] = useState("");
  const [agent, setAgent] = useState("");
  const [modelId, setModelId] = useState(() => getPrefs().defaultModel);
  const [prompt, setPrompt] = useState("");
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState("");
  const [warning, setWarning] = useState("");
  // Where the thread will run: the active project's folder, shown so a
  // thread is never silently scoped to the server's working directory.
  const [projectDirectory, setProjectDirectory] = useState<string | undefined>(undefined);
  const [directoryResolved, setDirectoryResolved] = useState(false);
  const [hasActiveProject, setHasActiveProject] = useState(() => getActiveProjectId() !== null);

  useEffect(() => {
    let live = true;
    setHasActiveProject(getActiveProjectId() !== null);
    void activeProjectDirectory().then((directory) => {
      if (live) {
        setProjectDirectory(directory);
        setDirectoryResolved(true);
      }
    });
    return () => {
      live = false;
    };
  }, []);

  // After a prompt failure the task already exists, so the form locks and the
  // warning stays readable until the user closes it.
  const busy = creating || warning.length > 0;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      if (!creating) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [creating, onClose]);

  const submit = async () => {
    if (busy) return;
    setError("");
    setWarning("");
    setCreating(true);
    try {
      const model = models.find((candidate) => candidate.id === modelId);
      const chosenModel: ModelRef | undefined = model
        ? { id: model.id, providerID: model.providerID ?? "" }
        : undefined;

      // Scope the thread to the active project (registering a legacy local
      // entry first). A failure here is shown, not silently rerouted to the
      // server's working directory.
      const location = await activeProjectLocation();
      const session = await createSession({
        title: title.trim() || undefined,
        agent: agent || undefined,
        model: chosenModel,
        ...(location ? { location } : {}),
      });

      const text = prompt.trim();
      if (text.length > 0) {
        const sent = await sendPrompt(session.id, text);
        if (!sent) {
          setWarning("The task was created, but its first prompt could not be sent.");
          await navigate({ to: "/thread/$id", params: { id: session.id } });
          return;
        }
      }

      await navigate({ to: "/thread/$id", params: { id: session.id } });
      onClose();
    } catch (cause) {
      setError(`Could not create the task: ${errorMessage(cause)}`);
    } finally {
      setCreating(false);
    }
  };

  const onSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void submit();
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLFormElement>) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void submit();
    }
  };

  return (
    <div className="fixed inset-0 z-50">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget && !creating) onClose();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div
          role="dialog"
          aria-modal="true"
          aria-label="New task"
          className="pointer-events-auto flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl"
        >
          <header className="flex shrink-0 items-start gap-3 border-b border-border px-5 py-4">
            <span className="grid size-8 shrink-0 place-items-center rounded-lg border border-border bg-surface text-accent">
              <Icon name="plus" className="size-4" />
            </span>
            <div className="min-w-0">
              <h2 className="text-base font-semibold text-foreground">New task</h2>
              <p className="mt-0.5 text-sm text-muted">
                Start a thread with an optional agent, model and first prompt.
              </p>
            </div>
          </header>

          <p className="shrink-0 border-b border-border px-5 py-2 text-xs text-muted">
            {projectDirectory ? (
              <>
                In project folder <code className="text-foreground">{projectDirectory}</code>
              </>
            ) : hasActiveProject ? (
              directoryResolved
                ? "The active project's folder could not be resolved — creating the thread will fail until the project is opened again."
                : "Resolving the active project folder…"
            ) : (
              "No active project — the thread will run in the rally server's working directory. Open a project first to scope it."
            )}
          </p>

          <form onSubmit={onSubmit} onKeyDown={onKeyDown} className="flex min-h-0 flex-col">
            <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
              <label className="block">
                <span className="mb-1.5 block text-sm font-medium text-foreground">Task title</span>
                <TextInput
                  autoFocus
                  value={title}
                  onChange={(event) => setTitle(event.currentTarget.value)}
                  placeholder="What should this task do?"
                  autoComplete="off"
                  maxLength={200}
                  disabled={busy}
                  className="w-full"
                />
                <span className="mt-1.5 block text-xs text-muted">
                  Optional; the first prompt is used when it is empty.
                </span>
              </label>

              <div className="grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="mb-1.5 block text-sm font-medium text-foreground">Agent</span>
                  <Select
                    value={agent}
                    onChange={(event) => setAgent(event.currentTarget.value)}
                    disabled={busy}
                    className="w-full"
                  >
                    <option value="">Default agent</option>
                    {agentsLoading && <option disabled>Loading agents…</option>}
                    {agents.map((item) => (
                      <option key={item.id} value={item.id}>
                        {item.name ?? item.id}
                      </option>
                    ))}
                  </Select>
                </label>

                <label className="block">
                  <span className="mb-1.5 block text-sm font-medium text-foreground">Model</span>
                  <Select
                    value={modelId}
                    onChange={(event) => setModelId(event.currentTarget.value)}
                    disabled={busy}
                    className="w-full"
                  >
                    <option value="">Default model</option>
                    {modelsLoading && <option disabled>Loading models…</option>}
                    {models.map((item) => (
                      <option key={item.id} value={item.id}>
                        {item.name ?? item.id}
                      </option>
                    ))}
                  </Select>
                </label>
              </div>

              <label className="block">
                <span className="mb-1.5 block text-sm font-medium text-foreground">
                  Initial prompt
                </span>
                <textarea
                  value={prompt}
                  onChange={(event) => setPrompt(event.currentTarget.value)}
                  rows={3}
                  placeholder="Give the agent its first instruction…"
                  disabled={busy}
                  className="block w-full resize-none rounded-lg border border-border bg-canvas px-2.5 py-2 text-sm text-foreground outline-none placeholder:text-muted focus:border-accent disabled:opacity-50"
                />
                <span className="mt-1.5 block text-xs text-muted">
                  Optional; sent as the first message.
                </span>
              </label>

              {error && (
                <p role="alert" className="text-xs text-danger">
                  {error}
                </p>
              )}
              {warning && (
                <p role="status" className="flex items-start gap-2 text-xs text-warning">
                  <Icon name="info" className="mt-0.5 size-3.5 shrink-0" />
                  <span>{warning}</span>
                </p>
              )}
            </div>

            <footer className="flex shrink-0 items-center justify-between gap-2 border-t border-border px-5 py-3">
              <span className="flex items-center gap-1 text-11 text-muted">
                <Kbd>ctrl</Kbd>
                <span>+</span>
                <Kbd>↵</Kbd>
                <span className="ml-1">to create</span>
              </span>
              <div className="flex items-center gap-2">
                {warning ? (
                  <Button variant="primary" onClick={onClose}>
                    Close
                  </Button>
                ) : (
                  <>
                    <Button variant="ghost" onClick={onClose} disabled={creating}>
                      Cancel
                    </Button>
                    <Button variant="primary" type="submit" disabled={creating}>
                      {creating ? "Creating…" : "Create task"}
                    </Button>
                  </>
                )}
              </div>
            </footer>
          </form>
        </div>
      </div>
    </div>
  );
}
