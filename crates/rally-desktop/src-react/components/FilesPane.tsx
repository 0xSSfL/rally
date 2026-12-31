/**
 * Files panel: a lazy file tree over the active project with a text viewer.
 *
 * Every entry comes from the `fs.*` routes (lib/files.ts), scoped to the
 * session's directory when the caller passes one (mirroring ChangesPane),
 * else the active project, else a folder picked here. Directories expand
 * one level at a time, files read into a capped viewer (images render as
 * images, Markdown gets a rendered/raw toggle), and the search box swaps
 * the tree for `fs.find` results. Refreshes are manual; nothing polls.
 *
 * Review comments: the viewer header comments on the whole file, and
 * selecting text in the viewer offers a comment on exactly those lines.
 * Both open the shared inline box from ChangesPane and land in the
 * composer's draft (never auto-sent); drafts survive pane tab switches
 * through the store in `lib/diffComment.ts`.
 */
import {
  Fragment,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import { activeProjectDirectory, pickFolder } from "../lib/api";
import {
  commentDrafts,
  commentTargetKey,
  fileSelectionTarget,
  selectionLineRange,
  wholeFileTarget,
  type CommentTarget,
} from "../lib/diffComment";
import {
  baseName,
  fileTone,
  fileUrl,
  isImagePath,
  isMarkdownPath,
  listDirectory,
  pathSegments,
  readFile,
  searchFiles,
  type DirectoryEntry,
} from "../lib/files";
import { CommentButton, InlineCommentBox } from "./ChangesPane";
import { Markdown } from "./Markdown";
import { Icon, type IconName } from "./icons";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function ToolButton({
  icon,
  label,
  disabled = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-muted"
    >
      <Icon name={icon} className="size-3.5" />
    </button>
  );
}

function Loading({ label }: { label: string }) {
  return (
    <div className="flex flex-1 items-center justify-center gap-2 p-6 text-11 text-muted">
      <Icon name="refresh" className="size-3.5 animate-spin" />
      {label}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Tree + viewer
// ---------------------------------------------------------------------------

interface DirState {
  entries: DirectoryEntry[];
  loading: boolean;
  error: string;
}

interface SearchState {
  loading: boolean;
  entries: DirectoryEntry[];
  error: string;
}

interface FileState {
  path: string;
  loading: boolean;
  error: string;
  text: string;
  truncated: boolean;
  binary: boolean;
}

const EMPTY_SEARCH: SearchState = { loading: false, entries: [], error: "" };

/** Text selected in the viewer, with the file lines it spans. */
interface SelectionState {
  path: string;
  text: string;
  startLine: number;
  endLine: number;
}

function FilesBrowser({
  directory,
  refreshToken,
}: {
  directory: string;
  refreshToken: number;
}) {
  const [dirs, setDirs] = useState<Record<string, DirState>>({});
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [currentDir, setCurrentDir] = useState("");
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState<SearchState>(EMPTY_SEARCH);
  const [viewing, setViewing] = useState<string | null>(null);
  const [fileState, setFileState] = useState<FileState | null>(null);
  const [selection, setSelection] = useState<SelectionState | null>(null);
  const [imageUrl, setImageUrl] = useState<string | null>(null);
  const [mdRendered, setMdRendered] = useState(true);
  // Restored from the shared store: switching pane tabs unmounts this pane,
  // and an open comment box (with its draft) reappears when its file is
  // opened again.
  const [openComment, setOpenCommentState] = useState<CommentTarget | null>(() =>
    commentDrafts.getOpen("files"),
  );
  const fileTextRef = useRef<HTMLPreElement | null>(null);

  const setOpenComment = (target: CommentTarget | null) => {
    commentDrafts.setOpen("files", target);
    setOpenCommentState(target);
  };
  const toggleComment = (target: CommentTarget) => {
    const open =
      openComment !== null && commentTargetKey(openComment) === commentTargetKey(target);
    setOpenComment(open ? null : target);
  };
  const dirGeneration = useRef(new Map<string, number>());
  const fileGeneration = useRef(0);
  const searchGeneration = useRef(0);
  const lastDirectory = useRef<string | null>(null);

  const loadDir = useCallback(
    async (path: string) => {
      const id = (dirGeneration.current.get(path) ?? 0) + 1;
      dirGeneration.current.set(path, id);
      setDirs((prev) => ({
        ...prev,
        [path]: { entries: prev[path]?.entries ?? [], loading: true, error: "" },
      }));
      try {
        const entries = await listDirectory(directory, path);
        if (dirGeneration.current.get(path) !== id) return;
        setDirs((prev) => ({ ...prev, [path]: { entries, loading: false, error: "" } }));
      } catch (error) {
        if (dirGeneration.current.get(path) !== id) return;
        setDirs((prev) => ({
          ...prev,
          [path]: { entries: [], loading: false, error: errorText(error) },
        }));
      }
    },
    [directory],
  );

  const openFile = useCallback(
    async (path: string) => {
      const id = ++fileGeneration.current;
      setViewing(path);
      setSelection(null);
      setImageUrl(null);
      setMdRendered(true);
      setFileState({ path, loading: true, error: "", text: "", truncated: false, binary: false });
      if (isImagePath(path)) {
        // Images render from the fs.read URL directly; reading them as
        // text would only produce the "Binary file" placeholder.
        try {
          const url = await fileUrl(directory, path);
          if (id !== fileGeneration.current) return;
          setImageUrl(url);
          setFileState({ path, loading: false, error: "", text: "", truncated: false, binary: false });
        } catch (error) {
          if (id !== fileGeneration.current) return;
          setFileState({ path, loading: false, error: errorText(error), text: "", truncated: false, binary: false });
        }
        return;
      }
      try {
        const contents = await readFile(directory, path);
        if (id !== fileGeneration.current) return;
        setFileState({ path, loading: false, error: "", ...contents });
      } catch (error) {
        if (id !== fileGeneration.current) return;
        setFileState({
          path,
          loading: false,
          error: errorText(error),
          text: "",
          truncated: false,
          binary: false,
        });
      }
    },
    [directory],
  );

  // First render loads the root; a refresh re-reads the root, every expanded
  // Suggested/launcher rows ask for a specific file (event + pending
  // stash for first mount, when no listener exists yet).
  useEffect(() => {
    const open = (path: string) => {
      if (!path || path.endsWith("/")) return;
      void openFile(path);
    };
    try {
      const pending = window.sessionStorage.getItem("rally.files.pending-path");
      if (pending) {
        window.sessionStorage.removeItem("rally.files.pending-path");
        open(pending);
      }
    } catch {
      // pending path is best effort
    }
    const onOpenPath = (event: Event) => {
      const path = (event as CustomEvent<{ path?: unknown }>).detail?.path;
      if (typeof path === "string") open(path);
    };
    window.addEventListener("rally:files-open-path", onOpenPath);
    return () => window.removeEventListener("rally:files-open-path", onOpenPath);
  }, [openFile]);

  // directory and the file on screen without collapsing the tree.
  useEffect(() => {
    const fresh = lastDirectory.current !== directory;
    lastDirectory.current = directory;
    if (fresh) {
      setDirs({});
      setExpanded(new Set());
      setCurrentDir("");
      setQuery("");
      setViewing(null);
      setFileState(null);
      void loadDir("");
      return;
    }
    void loadDir("");
    for (const path of expanded) void loadDir(path);
    if (viewing) void openFile(viewing);
    // `expanded` / `viewing` are read at refresh time on purpose: they are not
    // what schedules a refresh.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [directory, refreshToken, loadDir]);

  // Debounced search; a stale response can never overwrite a newer query.
  useEffect(() => {
    const id = ++searchGeneration.current;
    const text = query.trim();
    if (!text) {
      setSearch(EMPTY_SEARCH);
      return;
    }
    setSearch((prev) => ({ ...prev, loading: true, error: "" }));
    const timer = window.setTimeout(() => {
      searchFiles(directory, text)
        .then((entries) => {
          if (id === searchGeneration.current) setSearch({ loading: false, entries, error: "" });
        })
        .catch((error: unknown) => {
          if (id === searchGeneration.current) {
            setSearch({ loading: false, entries: [], error: errorText(error) });
          }
        });
    }, 180);
    return () => window.clearTimeout(timer);
  }, [query, directory]);

  const toggleDir = useCallback(
    (path: string) => {
      setCurrentDir(path);
      if (expanded.has(path)) {
        setExpanded((prev) => {
          const next = new Set(prev);
          next.delete(path);
          return next;
        });
        return;
      }
      setExpanded((prev) => new Set(prev).add(path));
      if (!dirs[path]) void loadDir(path);
    },
    [dirs, expanded, loadDir],
  );

  /** Breadcrumb click: expand every ancestor of `path` and focus it. */
  const revealDir = useCallback(
    (path: string) => {
      setCurrentDir(path);
      setViewing(null);
      const ancestors: string[] = [];
      const parts = pathSegments(path);
      for (let index = 1; index <= parts.length; index++) {
        ancestors.push(parts.slice(0, index).join("/"));
      }
      setExpanded((prev) => {
        const next = new Set(prev);
        let changed = false;
        for (const ancestor of ancestors) {
          if (next.has(ancestor)) continue;
          next.add(ancestor);
          changed = true;
        }
        return changed ? next : prev;
      });
      for (const ancestor of ancestors) if (!dirs[ancestor]) void loadDir(ancestor);
    },
    [dirs, loadDir],
  );

  // Line-number gutter: one number per line, generated from the same text so
  // the two <pre> columns always line up.
  const gutter = useMemo(() => {
    const text = fileState?.text ?? "";
    if (!text) return "";
    let lines = 1;
    for (let index = 0; index < text.length; index++) {
      if (text.charCodeAt(index) === 10) lines++;
    }
    let out = "";
    for (let line = 1; line <= lines; line++) {
      out += line === lines ? String(line) : `${line}\n`;
    }
    return out;
  }, [fileState?.text]);

  /**
   * Read the browser selection inside the file text and map it to file
   * lines. The viewer renders the file as one text node, so a range from
   * the start of the <pre> to the selection start gives the exact character
   * offset. Runs on mouse-up and key-up (shift-selection); a collapsed or
   * outside selection leaves the previous offer untouched so clicking the
   * Comment button cannot race it away.
   */
  const captureSelection = () => {
    const pre = fileTextRef.current;
    const browserSelection = window.getSelection();
    if (!pre || !viewing || !fileState || fileState.path !== viewing) return;
    if (!browserSelection || browserSelection.isCollapsed || browserSelection.rangeCount === 0) {
      return;
    }
    const range = browserSelection.getRangeAt(0);
    if (!pre.contains(range.startContainer) || !pre.contains(range.endContainer)) return;
    const text = range.toString();
    if (!text.trim()) return;
    const prefix = document.createRange();
    prefix.selectNodeContents(pre);
    prefix.setEnd(range.startContainer, range.startOffset);
    const startOffset = prefix.toString().length;
    const { startLine, endLine } = selectionLineRange(
      fileState.text,
      startOffset,
      startOffset + text.length,
    );
    setSelection({ path: viewing, text, startLine, endLine });
  };

  const renderDir = (path: string, depth: number): ReactNode => {
    const state = dirs[path];
    if (!state) return null;
    const indent = 6 + depth * 14;
    return (
      <>
        {state.loading && state.entries.length === 0 && (
          <p
            className="flex items-center gap-2 py-1.5 pr-2 text-11 text-muted"
            style={{ paddingLeft: indent }}
          >
            <Icon name="refresh" className="size-3 animate-spin" />
            Loading…
          </p>
        )}
        {state.error && (
          <p className="py-1.5 pr-2 text-11 text-danger" style={{ paddingLeft: indent }}>
            {state.error}
          </p>
        )}
        {!state.loading && !state.error && state.entries.length === 0 && (
          <p className="py-1.5 pr-2 text-11 italic text-muted" style={{ paddingLeft: indent }}>
            Empty folder
          </p>
        )}
        {state.entries.map((entry) => {
          const open = entry.type === "directory" && expanded.has(entry.path);
          return (
            <Fragment key={entry.path}>
              <button
                type="button"
                title={entry.path}
                aria-expanded={entry.type === "directory" ? open : undefined}
                onClick={() =>
                  entry.type === "directory" ? toggleDir(entry.path) : void openFile(entry.path)
                }
                className={`flex w-full items-center gap-1.5 rounded-md py-0.5 pr-2 text-left outline-none hover:bg-raised ${
                  (entry.type === "directory" && currentDir === entry.path) ||
                  (entry.type === "file" && viewing === entry.path)
                    ? "bg-raised"
                    : ""
                }`}
                style={{ paddingLeft: indent }}
              >
                <span className="grid size-4 shrink-0 place-items-center text-muted">
                  {entry.type === "directory" && (
                    <Icon name={open ? "chevronDown" : "chevronRight"} className="size-3" />
                  )}
                </span>
                <Icon
                  name={entry.type === "directory" ? "folder" : "file"}
                  className={`size-3.5 shrink-0 ${
                    entry.type === "directory" ? "text-sky-300/80" : fileTone(entry.name)
                  }`}
                />
                <span className="min-w-0 flex-1 truncate font-mono text-11 text-foreground" title={entry.path}>
                  {entry.name}
                </span>
                {entry.type === "directory" && open && (
                  <span className="shrink-0 text-3xs tabular-nums text-muted">
                    {dirs[entry.path]?.entries.length ?? ""}
                  </span>
                )}
              </button>
              {open && renderDir(entry.path, depth + 1)}
            </Fragment>
          );
        })}
      </>
    );
  };

  const project = baseName(directory) || directory;
  const segments = pathSegments(currentDir);

  const wholeTarget = viewing ? wholeFileTarget(viewing) : null;
  const selectionTarget =
    selection && selection.path === viewing
      ? fileSelectionTarget(selection.path, selection.text, selection.startLine, selection.endLine)
      : null;
  const commentOpenFor = (target: CommentTarget | null) =>
    target !== null &&
    openComment !== null &&
    commentTargetKey(openComment) === commentTargetKey(target);
  // The box shows only for the file on screen; a restored box for another
  // file waits (draft intact) until that file is opened again.
  const visibleComment =
    openComment && viewing && openComment.path === viewing ? openComment : null;

  const viewer = (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-9 shrink-0 items-center gap-1 border-b border-border px-2">
        <ToolButton
          icon="arrowLeft"
          label="Back to files"
          onClick={() => {
            setViewing(null);
            setSelection(null);
          }}
        />
        <span
          className="min-w-0 flex-1 truncate font-mono text-11 text-foreground"
          title={viewing ?? undefined}
        >
          {viewing}
        </span>
        {viewing && isMarkdownPath(viewing) && fileState?.text && (
          <button
            type="button"
            aria-pressed={mdRendered}
            onClick={() => setMdRendered((value) => !value)}
            className="inline-flex h-6 shrink-0 items-center rounded-md px-1.5 text-3xs font-medium text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            {mdRendered ? "Raw" : "Preview"}
          </button>
        )}
        {wholeTarget && (
          <CommentButton
            labelled
            active={commentOpenFor(wholeTarget)}
            label={`Comment on ${wholeTarget.path}`}
            onClick={() => toggleComment(wholeTarget)}
          />
        )}
      </div>
      {selectionTarget && selection && (
        <div className="flex shrink-0 items-center gap-1.5 border-b border-border bg-raised/40 px-2 py-1">
          <span className="min-w-0 flex-1 truncate text-11 text-muted">
            Selected{" "}
            {selection.startLine === selection.endLine
              ? `line ${selection.startLine}`
              : `lines ${selection.startLine}–${selection.endLine}`}
          </span>
          <CommentButton
            labelled
            active={commentOpenFor(selectionTarget)}
            label={`Comment on selected lines ${selection.startLine}–${selection.endLine} of ${selection.path}`}
            onClick={() => toggleComment(selectionTarget)}
          />
          <button
            type="button"
            aria-label="Clear selection"
            title="Clear selection"
            onClick={() => {
              setSelection(null);
              window.getSelection()?.removeAllRanges();
            }}
            className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            <Icon name="x" className="size-3.5" />
          </button>
        </div>
      )}
      {visibleComment && (
        <InlineCommentBox target={visibleComment} onClose={() => setOpenComment(null)} />
      )}
      {fileState?.loading ? (
        <Loading label="Reading file…" />
      ) : fileState?.error ? (
        <p className="p-4 text-11 text-danger">{fileState.error}</p>
      ) : fileState?.binary ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-11 text-muted">
          <Icon name="file" className="size-5" />
          Binary file
        </div>
      ) : fileState && imageUrl ? (
        <div className="min-h-0 flex-1 overflow-auto bg-canvas p-3">
          <img
            src={imageUrl}
            alt={viewing ?? "image"}
            className="mx-auto max-w-full rounded-md"
            onError={() => setImageUrl(null)}
          />
        </div>
      ) : fileState ? (
        <>
          {fileState.truncated && (
            <p className="shrink-0 border-b border-border bg-warning/10 px-3 py-1.5 text-3xs text-warning">
              Large file: showing the first 512 KB.
            </p>
          )}
          {fileState.text && viewing && isMarkdownPath(viewing) && mdRendered ? (
            <div className="min-h-0 flex-1 overflow-auto px-3 py-2">
              <Markdown text={fileState.text} size="compact" />
            </div>
          ) : fileState.text ? (
            <div className="min-h-0 flex-1 overflow-auto">
              <div className="flex min-h-full min-w-max font-mono text-11 leading-[1.55]">
                <pre
                  aria-hidden="true"
                  className="sticky left-0 z-[1] shrink-0 select-none border-r border-border bg-surface py-2 pr-2 pl-2 text-right text-muted"
                >
                  {gutter}
                </pre>
                <pre
                  ref={fileTextRef}
                  onMouseUp={captureSelection}
                  onKeyUp={captureSelection}
                  className="flex-1 py-2 pr-4 pl-3 whitespace-pre"
                >
                  {fileState.text}
                </pre>
              </div>
            </div>
          ) : (
            <p className="p-4 text-11 text-muted">Empty file</p>
          )}
        </>
      ) : null}
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-col gap-1.5 border-b border-border px-2 py-2">
        <div className="flex min-w-0 items-center gap-0.5 overflow-x-auto whitespace-nowrap text-11">
          <button
            type="button"
            title={directory}
            onClick={() => revealDir("")}
            className="shrink-0 rounded px-1 py-0.5 text-muted outline-none hover:bg-raised hover:text-foreground"
          >
            {project}
          </button>
          {segments.map((segment, index) => {
            const path = segments.slice(0, index + 1).join("/");
            return (
              <Fragment key={path}>
                <Icon name="chevronRight" className="size-3 shrink-0 text-muted/60" />
                <button
                  type="button"
                  title={path}
                  onClick={() => revealDir(path)}
                  className={`shrink-0 rounded px-1 py-0.5 outline-none hover:bg-raised hover:text-foreground ${
                    index === segments.length - 1 ? "text-foreground" : "text-muted"
                  }`}
                >
                  {segment}
                </button>
              </Fragment>
            );
          })}
        </div>
        <form
          className="flex h-7 items-center gap-1.5 rounded-md border border-border bg-raised px-2 focus-within:border-accent/60"
          onSubmit={(event) => event.preventDefault()}
        >
          <Icon name="search" className="size-3.5 shrink-0 text-muted" />
          <input
            aria-label="Search files"
            placeholder="Search files"
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              // The results replace the tree, so leave the viewer to show them.
              if (event.target.value) setViewing(null);
            }}
            className="min-w-0 flex-1 bg-transparent text-11 text-foreground outline-none placeholder:text-muted"
          />
          {query && (
            <button
              type="button"
              aria-label="Clear search"
              title="Clear search"
              onClick={() => setQuery("")}
              className="grid size-5 shrink-0 place-items-center rounded-sm text-muted outline-none hover:text-foreground"
            >
              <Icon name="x" className="size-3" />
            </button>
          )}
        </form>
      </div>

      {viewing ? (
        viewer
      ) : query.trim() ? (
        <div className="min-h-0 flex-1 overflow-y-auto p-1">
          {search.loading && (
            <p className="flex items-center gap-2 px-2 py-1.5 text-11 text-muted">
              <Icon name="refresh" className="size-3 animate-spin" />
              Searching…
            </p>
          )}
          {search.error && <p className="px-2 py-3 text-11 text-danger">{search.error}</p>}
          {!search.loading && !search.error && search.entries.length === 0 && (
            <p className="px-2 py-6 text-center text-11 text-muted">
              No files match “{query.trim()}”.
            </p>
          )}
          {search.entries.map((entry) => (
            <button
              key={entry.path}
              type="button"
              title={entry.path}
              onClick={() => void openFile(entry.path)}
              className="flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left outline-none hover:bg-raised"
            >
              <Icon name="file" className="size-3.5 shrink-0 text-muted" />
              <span className="min-w-0 flex-1 truncate font-mono text-11 text-foreground">
                {entry.path}
              </span>
            </button>
          ))}
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto p-1">{renderDir("", 0)}</div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/**
 * The docked Files column's content: resolve the active project (or a folder
 * the user picked here), then hand the tree to `FilesBrowser`. The refresh
 * button lives in this header and reaches the tree through `refreshToken`.
 */
export function FilesPane({ directory: sessionDirectory }: { directory?: string }) {
  const [activeDirectory, setActiveDirectory] = useState<string | null>(null);
  const [pickedDirectory, setPickedDirectory] = useState<string | null>(null);
  const [resolving, setResolving] = useState(!sessionDirectory);
  const [picking, setPicking] = useState(false);
  const [refreshToken, setRefreshToken] = useState(0);
  // A folder picked here wins; then the session's own directory (so the
  // tree matches the thread on screen even when no project is "active");
  // then the active project.
  const directory = pickedDirectory ?? sessionDirectory ?? activeDirectory;

  useEffect(() => {
    if (sessionDirectory) {
      setResolving(false);
      return;
    }
    let live = true;
    setResolving(true);
    void Promise.resolve(activeProjectDirectory())
      .then((dir) => {
        if (!live) return;
        setActiveDirectory(dir ?? null);
        setResolving(false);
      })
      .catch(() => {
        if (!live) return;
        setActiveDirectory(null);
        setResolving(false);
      });
    return () => {
      live = false;
    };
  }, [sessionDirectory]);

  const choose = useCallback(async () => {
    setPicking(true);
    try {
      const picked = await pickFolder("Choose a folder to browse");
      if (picked) setPickedDirectory(picked);
    } finally {
      setPicking(false);
    }
  }, []);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-10 shrink-0 items-center gap-1 border-b border-border px-2">
        <h2 className="px-1 text-sm font-medium text-foreground">Files</h2>
        <span className="min-w-0 flex-1 truncate px-1 text-3xs text-muted" title={directory ?? undefined}>
          {directory ?? "No project"}
        </span>
        <ToolButton
          icon="refresh"
          label="Refresh files"
          disabled={!directory}
          onClick={() => setRefreshToken((value) => value + 1)}
        />
      </div>
      {resolving ? (
        <Loading label="Finding the active project…" />
      ) : directory ? (
        <FilesBrowser key={directory} directory={directory} refreshToken={refreshToken} />
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
          <div className="grid size-10 place-items-center rounded-lg border border-border bg-surface text-muted">
            <Icon name="folder" className="size-5" />
          </div>
          <div>
            <p className="text-sm font-medium text-foreground">No project open</p>
            <p className="mt-1 text-11 text-muted">Choose a folder to browse its files.</p>
          </div>
          <button
            type="button"
            disabled={picking}
            onClick={() => void choose()}
            className="inline-flex h-8 items-center gap-2 rounded-md bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-50"
          >
            <Icon name="folder" className="size-3.5" />
            {picking ? "Choosing…" : "Choose folder"}
          </button>
        </div>
      )}
    </div>
  );
}
