/** Chat primitives: the centered hero, the transcript and the composer. */
import { useNavigate } from "@tanstack/react-router";
import {
  memo,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent,
  type KeyboardEvent,
  type SyntheticEvent,
} from "react";

import {
  activeProjectDirectory,
  listAgents,
  listProjects,
  listProviders,
  listSkills,
  type AgentInfo,
  type FileSystemEntry,
  type MessageInfo,
  type ModelInfo,
  type ModelRef,
  type ProjectInfo,
  type ProviderInfo,
  type SkillInfo,
} from "../lib/api";
import { copyText } from "../lib/clipboard";
import { pushPromptHistory, readPromptHistory } from "../lib/composer";
import {
  insertMention,
  mentionToken,
  recentMentions,
  rememberMention,
  replaceToken,
  searchProjectFiles,
} from "../lib/mentions";
import { useDismiss, useRemote } from "../lib/hooks";
import { Icon, type IconName } from "./icons";
import { PromptQueue, type QueuedPrompt } from "./PromptQueue";
import { Suggestions, type Suggestion, type SuggestionSection } from "./Suggestions";
import { Markdown } from "./Markdown";

export function Hero() {
  return (
    <div className="group/draft-hero relative mx-auto w-full max-w-[var(--chat-content-max-width)] px-6 text-center">
      <h1 className="flex w-full flex-col items-center justify-center gap-2 text-center font-normal text-xl text-foreground tracking-tight sm:text-2xl">
        <span className="max-w-full">
          What should we build in <span className="font-medium">rally</span>?
        </span>
      </h1>
      <p className="mt-2 text-base text-muted-foreground">
        Start a task and rally&apos;s agents will take it from here.
      </p>
    </div>
  );
}

export interface SendPayload {
  text: string;
  model: ModelRef | null;
  effort: Effort;
}

const EFFORTS = ["low", "medium", "high"] as const;
type Effort = (typeof EFFORTS)[number];

type Trigger = "/" | "@" | "$";

interface DraftToken {
  trigger: Trigger;
  /** Index of the trigger character. */
  start: number;
  /** End of the word, so acceptance replaces the whole token. */
  end: number;
  /** Text between the trigger and the caret, used for filtering. */
  query: string;
}

/** The `/ @ $` token around the caret, if the caret sits inside one. */
function tokenAt(value: string, caret: number): DraftToken | null {
  const at = Math.min(Math.max(caret, 0), value.length);
  let start = at;
  while (start > 0 && !/\s/.test(value[start - 1] ?? "")) start -= 1;
  const trigger = value[start];
  if (trigger !== "/" && trigger !== "@" && trigger !== "$") return null;
  let end = at;
  while (end < value.length && !/\s/.test(value[end] ?? "")) end += 1;
  return { trigger, start, end, query: value.slice(start + 1, at) };
}

/** Substring first, then subsequence; null means "no match". */
function matchScore(query: string, candidate: string): number | null {
  const needle = query.toLowerCase();
  if (needle.length === 0) return 0;
  const haystack = candidate.toLowerCase();
  const index = haystack.indexOf(needle);
  if (index === 0) return 3;
  if (index > 0) return 2;
  let at = 0;
  for (const char of haystack) {
    if (char === needle[at]) at += 1;
    if (at === needle.length) return 1;
  }
  return null;
}

function filterSuggestions(items: Suggestion[], query: string): Suggestion[] {
  const scored: Array<{ item: Suggestion; score: number; order: number }> = [];
  items.forEach((item, order) => {
    const score = matchScore(query, `${item.label} ${item.hint ?? ""}`);
    if (score !== null) scored.push({ item, score, order });
  });
  scored.sort((a, b) => b.score - a.score || a.order - b.order);
  return scored.map((entry) => entry.item);
}

// ---------------------------------------------------------------------------
// Model picker
// ---------------------------------------------------------------------------

interface ModelOption {
  id: string;
  name: string;
  providerID: string;
}

interface ModelGroup {
  /** Provider id; "" is the Default group. */
  id: string;
  name: string;
  models: ModelOption[];
}

/** Static Tailwind classes, cycled per provider so each keeps a stable dot. */
const PROVIDER_DOT_CLASSES = [
  "bg-accent",
  "bg-success",
  "bg-warning",
  "bg-danger",
  "bg-muted",
  "bg-primary",
] as const;

function providerDotClass(id: string): string {
  if (id.length === 0) return "bg-muted";
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return PROVIDER_DOT_CLASSES[hash % PROVIDER_DOT_CLASSES.length] ?? "bg-muted";
}

/**
 * Group models by provider, Default first. The Default group always leads
 * with the "Default model" row so clearing the choice stays one click away.
 */
function buildModelGroups(models: ModelInfo[], providers: ProviderInfo[]): ModelGroup[] {
  const providerName = (id: string): string =>
    providers.find((provider) => provider.id === id)?.name ?? id;
  const groups: ModelGroup[] = [
    {
      id: "",
      name: "Default",
      models: [
        { id: "", name: "Default model", providerID: "" },
        ...models
          .filter((model) => !model.providerID)
          .map((model) => ({ id: model.id, name: model.name ?? model.id, providerID: "" })),
      ],
    },
  ];
  const byProvider = new Map<string, ModelOption[]>();
  for (const model of models) {
    const providerID = model.providerID;
    if (!providerID) continue;
    const entries = byProvider.get(providerID) ?? [];
    entries.push({ id: model.id, name: model.name ?? model.id, providerID });
    byProvider.set(providerID, entries);
  }
  for (const [id, entries] of byProvider) {
    groups.push({ id, name: providerName(id), models: entries });
  }
  return groups;
}

interface CommandEntry {
  name: string;
  hint: string;
  icon: IconName;
}

const COMMANDS: readonly CommandEntry[] = [
  { name: "new", hint: "New thread", icon: "plus" },
  { name: "settings", hint: "Open settings", icon: "settings" },
  { name: "model", hint: "Choose a model", icon: "cube" },
  { name: "effort", hint: "Cycle reasoning effort", icon: "bolt" },
  { name: "terminal", hint: "Toggle the terminal", icon: "terminal" },
  { name: "clear", hint: "Clear the draft", icon: "x" },
  { name: "help", hint: "Show commands", icon: "info" },
];

interface SuggestionSet {
  title: string;
  items: Suggestion[];
  /** Grouped rendering (the `@` menu); `items` stays the flat keyboard list. */
  sections?: SuggestionSection[];
  /** Muted line under the list: counts, hints, or why the list is empty. */
  status?: string;
  loading: boolean;
}

export interface ComposerProps {
  onSend: (payload: SendPayload) => void | Promise<void>;
  models?: ModelInfo[];
  disabled?: boolean;
  autoFocus?: boolean;
  /** Working directory of the open project, used to scope `@` file search. */
  directory?: string;
  /** A turn is running: the send button becomes a stop button. */
  busy?: boolean;
  onStop?: () => void | Promise<void>;
  /** Prompts waiting in the server inbox, shown above the draft. */
  queued?: QueuedPrompt[];
  onCancelQueued?: (id: string) => void;
}

export function Composer({
  onSend,
  models = [],
  disabled = false,
  autoFocus = false,
  directory,
  busy = false,
  onStop,
  queued = [],
  onCancelQueued,
}: ComposerProps) {
  const navigate = useNavigate();
  // State stays local so typing never re-renders the transcript or sidebar.
  const [text, setText] = useState("");
  const [caret, setCaret] = useState(0);
  const [effort, setEffort] = useState<Effort>("medium");
  const [modelId, setModelId] = useState("");
  const [modelOpen, setModelOpen] = useState(false);
  const [modelSearch, setModelSearch] = useState("");
  const [activeProviderId, setActiveProviderId] = useState("");
  const [activeModelIndex, setActiveModelIndex] = useState(0);
  const [sending, setSending] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const [history, setHistory] = useState<string[]>(readPromptHistory);
  const [historyIndex, setHistoryIndex] = useState<number | null>(null);
  const [historyDraft, setHistoryDraft] = useState("");
  const areaRef = useRef<HTMLTextAreaElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const modelTriggerRef = useRef<HTMLButtonElement>(null);
  const modelPickerRef = useRef<HTMLDivElement>(null);
  const modelSearchRef = useRef<HTMLInputElement>(null);
  const modelListRef = useRef<HTMLDivElement>(null);

  // The token under the caret decides both the catalog to load and the menu.
  // `@` uses its own parser (word boundaries, quoted paths); `/` and `$` keep
  // the simple word scan.
  const mention = mentionToken(text, caret);
  const token = mention ? null : tokenAt(text, caret);
  const tokenKey = mention ? `@:${mention.query}` : token ? `${token.trigger}:${token.query}` : "";
  const mentionActive = mention !== null;
  const skillActive = mentionActive || token?.trigger === "$";
  const filesActive = mentionActive && mention.query.length >= 1;

  // The search directory resolves once per project: the session's directory
  // when the route knows it, else the active project's. The server resolves
  // `location[directory]`, so searching without one would scan its own cwd
  // and return unrelated files.
  const [projectDirectory, setProjectDirectory] = useState<string | undefined>(directory);
  useEffect(() => {
    if (directory) {
      setProjectDirectory(directory);
      return;
    }
    let cancelled = false;
    void Promise.resolve(activeProjectDirectory()).then((resolved) => {
      if (!cancelled) setProjectDirectory(resolved);
    });
    return () => {
      cancelled = true;
    };
  }, [directory]);

  // Debounce the file query so typing does not fire one request per keystroke.
  const [fileQuery, setFileQuery] = useState("");
  useEffect(() => {
    if (!mentionActive) {
      setFileQuery("");
      return;
    }
    const query = mention?.query ?? "";
    const timer = window.setTimeout(() => setFileQuery(query), 120);
    return () => window.clearTimeout(timer);
  }, [mentionActive, mention?.query]);

  // Catalogs load lazily, once, when their trigger is typed; never polled.
  const { data: agents, loading: agentsLoading } = useRemote<AgentInfo[]>(
    () => (mentionActive ? listAgents() : Promise.resolve([])),
    [],
    [mentionActive],
  );
  const { data: skills, loading: skillsLoading } = useRemote<SkillInfo[]>(
    () => (skillActive ? listSkills() : Promise.resolve([])),
    [],
    [skillActive],
  );
  const { data: projects, loading: projectsLoading } = useRemote<ProjectInfo[]>(
    () => (mentionActive ? listProjects() : Promise.resolve([])),
    [],
    [mentionActive],
  );
  const { data: files, loading: filesLoading } = useRemote<FileSystemEntry[]>(
    () =>
      filesActive && projectDirectory
        ? searchProjectFiles(projectDirectory, fileQuery)
        : Promise.resolve([]),
    [],
    [filesActive, projectDirectory, fileQuery],
  );
  // Provider names are only needed while the picker is open.
  const { data: providers } = useRemote<ProviderInfo[]>(
    () => (modelOpen ? listProviders() : Promise.resolve([])),
    [],
    [modelOpen],
  );

  const modelGroups = buildModelGroups(models, providers);
  const providerCount = modelGroups.filter((group) => group.id !== "").length;
  const selectedModelName =
    modelGroups
      .flatMap((group) => group.models)
      .find((option) => option.id === modelId)?.name ??
    (modelId || "Default model");

  const search = modelSearch.trim().toLowerCase();
  const matchesSearch = (value: string) => value.toLowerCase().includes(search);
  const filteredGroups =
    search.length === 0
      ? modelGroups
      : modelGroups
          .map((group) => {
            const providerMatches = matchesSearch(group.name) || matchesSearch(group.id);
            return {
              ...group,
              models: group.models.filter(
                (option) =>
                  providerMatches || matchesSearch(option.name) || matchesSearch(option.id),
              ),
            };
          })
          .filter((group) => group.models.length > 0);
  const activeGroup =
    filteredGroups.find((group) => group.id === activeProviderId) ?? filteredGroups[0];
  const activeModelPosition = activeGroup
    ? Math.min(activeModelIndex, activeGroup.models.length - 1)
    : -1;
  const activeModel =
    activeModelPosition >= 0 ? activeGroup?.models[activeModelPosition] : undefined;

  let suggestionSet: SuggestionSet = { title: "", items: [], loading: false };
  if (token?.trigger === "/") {
    suggestionSet = {
      title: "Commands",
      items: filterSuggestions(
        COMMANDS.map((command) => ({
          id: command.name,
          label: `/${command.name}`,
          hint: command.hint,
          icon: command.icon,
          kind: "command",
        })),
        token.query,
      ),
      loading: false,
    };
  } else if (mentionActive) {
    // Project files lead, then the catalogs. With no query yet, recent files
    // stand in for the search (an empty query returns nothing server-side).
    const filePaths =
      mention && mention.query.length >= 1
        ? files.slice(0, 20).map((file) => file.path)
        : recentMentions();
    const fileItems = filePaths.map(
      (path): Suggestion => ({
        id: `file:${path}`,
        label: path,
        hint: "file",
        icon: "file",
        kind: "mention",
        insert: path,
      }),
    );
    const catalogItems = [
      ...agents.map(
        (agent): Suggestion => ({
          id: `agent:${agent.id}`,
          label: agent.name ?? agent.id,
          hint: agent.description ?? "agent",
          icon: "bot",
          kind: "mention",
          insert: agent.name ?? agent.id,
        }),
      ),
      ...skills.map(
        (skill): Suggestion => ({
          id: `skill:${skill.name}`,
          label: skill.name,
          hint: skill.description ?? "skill",
          icon: "spark",
          kind: "mention",
          insert: skill.name,
        }),
      ),
      ...projects.map(
        (project): Suggestion => ({
          id: `project:${project.id}`,
          label: project.name ?? project.worktree ?? project.id,
          hint: project.worktree ?? "project",
          icon: "folder",
          kind: "mention",
          insert: project.name ?? project.worktree ?? project.id,
        }),
      ),
    ];
    const sections: SuggestionSection[] = [
      { id: "files", title: mention?.query ? "Project files" : "Recent files", items: fileItems },
      {
        id: "catalogs",
        title: "Agents & skills",
        items: filterSuggestions(catalogItems, mention?.query ?? ""),
      },
    ];
    suggestionSet = {
      title: "Mentions",
      sections,
      items: sections.flatMap((section) => section.items),
      status: !projectDirectory
        ? "Open a project to mention its files"
        : mention && mention.query.length >= 1
          ? filesLoading
            ? "Searching…"
            : `${fileItems.length} file${fileItems.length === 1 ? "" : "s"}`
          : fileItems.length > 0
            ? "Recently mentioned"
            : "Type to search project files",
      loading: agentsLoading || skillsLoading || projectsLoading || filesLoading,
    };
  } else if (token?.trigger === "$") {
    suggestionSet = {
      title: "Skills",
      items: filterSuggestions(
        skills.map(
          (skill): Suggestion => ({
            id: `skill:${skill.name}`,
            label: skill.name,
            hint: skill.description ?? "skill",
            icon: "spark",
            kind: "skill",
            insert: skill.name,
          }),
        ),
        token.query,
      ),
      loading: skillsLoading,
    };
  }

  const suggestionsOpen =
    (mention !== null || token !== null) &&
    !dismissed &&
    !disabled &&
    (suggestionSet.items.length > 0 || suggestionSet.loading);
  const activeSuggestion =
    suggestionSet.items.length > 0
      ? suggestionSet.items[Math.min(activeIndex, suggestionSet.items.length - 1)]
      : undefined;

  // A new token (or a narrower query) starts the highlight at the top again.
  useEffect(() => {
    setActiveIndex(0);
  }, [tokenKey]);

  useDismiss(modelOpen, () => setModelOpen(false));

  // A pointer outside the composer closes the suggestion menu (a click on a
  // suggestion row is inside the form and must still accept it); losing the
  // window closes it too, so it never reopens stale.
  useEffect(() => {
    if (!suggestionsOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (formRef.current?.contains(target)) return;
      setDismissed(true);
    };
    const onBlur = () => setDismissed(true);
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("blur", onBlur);
    };
  }, [suggestionsOpen]);

  // Focus the search as soon as the picker mounts, so typing filters directly.
  useEffect(() => {
    if (!modelOpen) return;
    modelSearchRef.current?.focus();
  }, [modelOpen]);

  // useDismiss handles Escape; a pointer down outside the picker closes it too.
  useEffect(() => {
    if (!modelOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (modelPickerRef.current?.contains(target)) return;
      if (modelTriggerRef.current?.contains(target)) return;
      setModelOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [modelOpen]);

  // Keep the keyboard highlight inside the right pane's scroll view.
  useEffect(() => {
    if (!modelOpen) return;
    const node = modelListRef.current?.querySelector<HTMLElement>(
      `[data-model-index="${activeModelPosition}"]`,
    );
    node?.scrollIntoView({ block: "nearest" });
  }, [modelOpen, activeProviderId, activeModelPosition, modelSearch]);

  const openModelPicker = () => {
    setModelSearch("");
    const groupIndex = Math.max(
      0,
      modelGroups.findIndex((group) => group.models.some((option) => option.id === modelId)),
    );
    const group = modelGroups[groupIndex];
    setActiveProviderId(group?.id ?? "");
    const optionIndex = group ? group.models.findIndex((option) => option.id === modelId) : -1;
    setActiveModelIndex(optionIndex >= 0 ? optionIndex : 0);
    setModelOpen(true);
  };

  const chooseModel = (id: string) => {
    setModelId(id);
    setModelOpen(false);
    modelTriggerRef.current?.focus();
  };

  const onModelTriggerKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === "Escape") {
      if (!modelOpen) return;
      event.preventDefault();
      setModelOpen(false);
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (modelOpen) {
        if (activeModel) chooseModel(activeModel.id);
      } else {
        openModelPicker();
      }
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!modelOpen) {
        openModelPicker();
        return;
      }
      const count = activeGroup?.models.length ?? 0;
      if (count === 0) return;
      const delta = event.key === "ArrowDown" ? 1 : -1;
      setActiveModelIndex((index) => (index + delta + count) % count);
    }
  };

  const onModelSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      setModelOpen(false);
      modelTriggerRef.current?.focus();
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const count = activeGroup?.models.length ?? 0;
      if (count === 0) return;
      const delta = event.key === "ArrowDown" ? 1 : -1;
      setActiveModelIndex((index) => (index + delta + count) % count);
      return;
    }
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      if (filteredGroups.length === 0) return;
      const current = Math.max(
        0,
        filteredGroups.findIndex((group) => group.id === activeGroup?.id),
      );
      const delta = event.key === "ArrowRight" ? 1 : -1;
      const group = filteredGroups[(current + delta + filteredGroups.length) % filteredGroups.length];
      if (group) {
        setActiveProviderId(group.id);
        setActiveModelIndex(0);
      }
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      if (activeModel) chooseModel(activeModel.id);
    }
  };

  // After clicking a pane, any printable key goes back to the search box.
  const onModelPickerKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.target === modelSearchRef.current) return;
    if (event.key.length !== 1 || event.key === " ") return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    event.preventDefault();
    modelSearchRef.current?.focus();
    setModelSearch((current) => current + event.key);
  };

  const resize = () => {
    const area = areaRef.current;
    if (!area) return;
    area.style.height = "auto";
    area.style.height = `${Math.min(area.scrollHeight, 200)}px`;
  };

  const placeCaret = (position: number) => {
    window.requestAnimationFrame(() => {
      const area = areaRef.current;
      if (!area) return;
      area.focus();
      area.setSelectionRange(position, position);
      setCaret(position);
      resize();
    });
  };

  // A reply's "Quote in reply" action inserts the quoted text at the caret.
  useEffect(() => {
    const onQuote = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail ?? "";
      if (!detail) return;
      const quoted = `${detail
        .split("\n")
        .map((line) => `> ${line}`)
        .join("\n")}\n\n`;
      const position = Math.min(caret, text.length);
      const next = text.slice(0, position) + quoted + text.slice(position);
      setText(next);
      setCaret(position + quoted.length);
      placeCaret(position + quoted.length);
    };
    window.addEventListener("rally:quote", onQuote);
    return () => window.removeEventListener("rally:quote", onQuote);
    // The listener reads the latest draft and caret through this closure.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [caret, text]);

  const cycleEffort = () => {
    setEffort((current) => EFFORTS[(EFFORTS.indexOf(current) + 1) % EFFORTS.length] ?? "medium");
  };

  /**
   * Run a `/` command. Returns true when the command already moved focus or
   * navigated, so the caller does not put the caret back in the textarea.
   */
  const runCommand = (name: string): boolean => {
    switch (name) {
      case "new":
        void navigate({ to: "/" });
        return true;
      case "settings":
        void navigate({ to: "/settings" });
        return true;
      case "model":
        openModelPicker();
        return true;
      case "effort":
        cycleEffort();
        return false;
      case "terminal":
        window.dispatchEvent(new Event("rally:toggle-terminal"));
        return false;
      case "clear":
        setText("");
        setCaret(0);
        return false;
      case "help":
        setText("/");
        setCaret(1);
        return false;
      default:
        return false;
    }
  };

  const applySuggestion = (item: Suggestion) => {
    if (item.kind === "command") {
      if (!token) return;
      const next = text.slice(0, token.start) + text.slice(token.end);
      setText(next);
      setCaret(token.start);
      const movedFocus = runCommand(item.id);
      if (!movedFocus) placeCaret(token.start);
      return;
    }
    if (mention) {
      // Files are inserted as `@path` (quoted when needed) and remembered;
      // agents, skills and projects keep their bare `@name`.
      const isFile = item.id.startsWith("file:");
      const insertion = isFile ? insertMention(item.insert ?? item.label) : `@${item.insert ?? item.label}`;
      if (isFile) rememberMention(item.insert ?? item.label);
      const next = replaceToken(text, mention, insertion);
      setText(next.text);
      setCaret(next.caret);
      placeCaret(next.caret);
      return;
    }
    if (!token) return;
    const inserted = `$${item.insert ?? item.label} `;
    const next = text.slice(0, token.start) + inserted + text.slice(token.end);
    const nextCaret = token.start + inserted.length;
    setText(next);
    setCaret(nextCaret);
    placeCaret(nextCaret);
  };

  const recallHistory = (direction: -1 | 1) => {
    if (history.length === 0) return;
    let nextIndex: number | null;
    let value: string;
    if (direction === -1) {
      if (historyIndex === null) {
        setHistoryDraft(text);
        nextIndex = history.length - 1;
      } else {
        nextIndex = Math.max(0, historyIndex - 1);
      }
      value = history[nextIndex] ?? "";
    } else {
      if (historyIndex === null) return;
      if (historyIndex >= history.length - 1) {
        nextIndex = null;
        value = historyDraft;
      } else {
        nextIndex = historyIndex + 1;
        value = history[nextIndex] ?? "";
      }
    }
    setHistoryIndex(nextIndex);
    setText(value);
    setCaret(value.length);
    // A recalled slash prompt should not immediately reopen the popover.
    setDismissed(true);
    placeCaret(value.length);
  };

  const modelRef = (): ModelRef | null => {
    const model = models.find((candidate) => candidate.id === modelId);
    if (!model) return null;
    return { id: model.id, providerID: model.providerID ?? "" };
  };

  const submit = async () => {
    const value = text.trim();
    if (value.length === 0 || sending || disabled) return;
    setSending(true);
    try {
      await onSend({ text: value, model: modelRef(), effort });
      setHistory(pushPromptHistory(value));
      setHistoryIndex(null);
      setHistoryDraft("");
      setText("");
      setCaret(0);
      setDismissed(false);
      const area = areaRef.current;
      if (area) area.style.height = "auto";
    } finally {
      setSending(false);
    }
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void submit();
  };

  const onChange = (event: ChangeEvent<HTMLTextAreaElement>) => {
    setText(event.currentTarget.value);
    setCaret(event.currentTarget.selectionStart ?? event.currentTarget.value.length);
    setDismissed(false);
    setHistoryIndex(null);
  };

  const onSelect = (event: SyntheticEvent<HTMLTextAreaElement>) => {
    setCaret(event.currentTarget.selectionStart ?? 0);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (suggestionsOpen) {
      if (event.key === "Escape") {
        event.preventDefault();
        setDismissed(true);
        return;
      }
      if (suggestionSet.items.length > 0) {
        if (event.key === "ArrowDown") {
          event.preventDefault();
          setActiveIndex((index) => (index + 1) % suggestionSet.items.length);
          return;
        }
        if (event.key === "ArrowUp") {
          event.preventDefault();
          setActiveIndex(
            (index) => (index - 1 + suggestionSet.items.length) % suggestionSet.items.length,
          );
          return;
        }
        if (event.key === "Tab" || (event.key === "Enter" && !event.shiftKey)) {
          event.preventDefault();
          if (activeSuggestion) applySuggestion(activeSuggestion);
          return;
        }
      }
    }
    if (event.key === "ArrowUp" && (historyIndex !== null || text.length === 0 || caret === 0)) {
      event.preventDefault();
      recallHistory(-1);
      return;
    }
    if (event.key === "ArrowDown" && historyIndex !== null) {
      event.preventDefault();
      recallHistory(1);
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void submit();
    }
  };

  return (
    <div className="relative flex w-full max-w-[var(--chat-content-max-width)] flex-col gap-1.5">
      <PromptQueue items={queued} onCancel={onCancelQueued} />
      <form
        ref={formRef}
        onSubmit={onSubmit}
        className="w-full rounded-2xl border border-border bg-surface shadow-sm outline-none focus-within:border-primary/70 focus-within:ring-1 focus-within:ring-primary/20"
      >
        <div data-chat-composer-body="true" className="relative px-4 pb-2 pt-3.5 sm:pt-4">
          <div className="relative">
            <textarea
              ref={areaRef}
              value={text}
              onChange={onChange}
              onSelect={onSelect}
              onKeyDown={onKeyDown}
              onInput={resize}
              rows={2}
              autoFocus={autoFocus}
              disabled={disabled || sending}
              aria-label="Message"
              aria-expanded={suggestionsOpen}
              aria-autocomplete="list"
              placeholder="Ask anything. @ files, $ skills, / commands"
              className="block max-h-[200px] w-full resize-none overflow-hidden bg-transparent text-base text-foreground outline-none placeholder:text-muted-foreground disabled:opacity-60"
            />
            {suggestionsOpen && (
              <Suggestions
                title={suggestionSet.title}
                trigger={mention ? "@" : token?.trigger}
                items={suggestionSet.items}
                sections={suggestionSet.sections}
                status={suggestionSet.status}
                activeIndex={activeIndex}
                loading={suggestionSet.loading}
                onAccept={applySuggestion}
                onHover={setActiveIndex}
              />
            )}
          </div>
          <div className="mt-2 flex items-center gap-2">
            <button
              ref={modelTriggerRef}
              type="button"
              onClick={() => (modelOpen ? setModelOpen(false) : openModelPicker())}
              onKeyDown={onModelTriggerKeyDown}
              aria-label="Model"
              aria-haspopup="dialog"
              aria-expanded={modelOpen}
              className="flex h-7 max-w-[10rem] items-center gap-1 rounded-md border border-border bg-canvas px-2 text-2xs text-muted outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
            >
              <span className="min-w-0 truncate">{selectedModelName}</span>
              <Icon name="chevronDown" className="size-3 shrink-0" />
            </button>
            <button
              type="button"
              onClick={cycleEffort}
              className="h-7 rounded-md border border-border bg-canvas px-2 text-2xs text-muted outline-none hover:text-foreground"
              title="Reasoning effort"
            >
              effort: {effort}
            </button>
            <span className="ml-auto text-3xs text-muted">
              {busy && onStop ? "↵ queue · ⇧↵ newline" : "↵ send · ⇧↵ newline"}
            </span>
            {busy && onStop ? (
              <button
                type="button"
                onClick={() => void onStop()}
                aria-label="Stop"
                title="Stop the running turn"
                className="flex size-8 shrink-0 items-center justify-center rounded-full bg-danger text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-primary"
              >
                <Icon name="x" className="size-4" />
              </button>
            ) : (
              <button
                type="submit"
                disabled={text.trim().length === 0 || sending || disabled}
                aria-label="Send message"
                className="flex size-8 shrink-0 items-center justify-center rounded-full bg-message-action text-message-action-foreground outline-none hover:bg-message-action-hover focus-visible:ring-2 focus-visible:ring-primary disabled:opacity-40"
              >
                <Icon name="send" className="size-4" />
              </button>
            )}
          </div>
        </div>
      </form>
      {modelOpen && (
        <div
          ref={modelPickerRef}
          role="dialog"
          aria-label="Choose a model"
          onKeyDown={onModelPickerKeyDown}
          className="absolute bottom-full left-0 z-40 mb-2 flex w-[520px] max-w-[min(520px,90vw)] flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-xl"
        >
          <div className="border-b border-border p-2">
            <input
              ref={modelSearchRef}
              value={modelSearch}
              onChange={(event) => setModelSearch(event.currentTarget.value)}
              onKeyDown={onModelSearchKeyDown}
              placeholder={`Search ${models.length} models, ${providerCount} providers…`}
              aria-label="Search models"
              className="h-8 w-full rounded-md border border-border bg-canvas px-2.5 text-xs text-foreground outline-none placeholder:text-muted focus:border-primary/70"
            />
          </div>
          <div className="flex min-h-0">
            <div
              role="listbox"
              aria-label="Providers"
              className="max-h-64 w-[180px] shrink-0 overflow-y-auto border-r border-border p-1"
            >
              {filteredGroups.length === 0 ? (
                <p className="px-2 py-2 text-2xs text-muted">No matches</p>
              ) : (
                filteredGroups.map((group) => {
                  const active = group.id === activeGroup?.id;
                  return (
                    <button
                      key={group.id || "default"}
                      type="button"
                      role="option"
                      aria-selected={active}
                      onClick={() => {
                        setActiveProviderId(group.id);
                        setActiveModelIndex(0);
                        modelSearchRef.current?.focus();
                      }}
                      className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none ${
                        active ? "bg-accent/15 text-accent" : "text-foreground hover:bg-raised"
                      }`}
                    >
                      <span
                        className={`size-2 shrink-0 rounded-full ${providerDotClass(group.id)}`}
                      />
                      <span className="min-w-0 truncate">{group.name}</span>
                    </button>
                  );
                })
              )}
            </div>
            <div
              ref={modelListRef}
              role="listbox"
              aria-label="Models"
              className="max-h-64 min-w-0 flex-1 overflow-y-auto p-1"
            >
              {activeGroup ? (
                activeGroup.models.map((option, index) => {
                  const selected = option.id === modelId;
                  const active = index === activeModelPosition;
                  return (
                    <button
                      key={option.id || "default"}
                      type="button"
                      role="option"
                      aria-selected={selected}
                      data-model-index={index}
                      onMouseEnter={() => setActiveModelIndex(index)}
                      onClick={() => chooseModel(option.id)}
                      className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none ${
                        active ? "bg-accent/15 text-accent" : "text-foreground hover:bg-raised"
                      }`}
                    >
                      <span className="min-w-0 flex-1 truncate">{option.name}</span>
                      {selected && <Icon name="check" className="size-3.5 shrink-0" />}
                    </button>
                  );
                })
              ) : (
                <p className="px-2 py-2 text-2xs text-muted">No models</p>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function assistantText(message: MessageInfo): string {
  const parts = message.content ?? [];
  return parts
    .filter((part) => part.type === "text" && typeof part.text === "string")
    .map((part) => part.text ?? "")
    .join("\n");
}

/** Local `HH:MM` for a message timestamp. */
function clock(ms: number | undefined): string | null {
  if (!ms) return null;
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function MessageTime({ ms }: { ms: number | undefined }) {
  const label = clock(ms);
  if (!label) return null;
  return (
    <time dateTime={new Date(ms!).toISOString()} className="text-3xs text-muted/80">
      {label}
    </time>
  );
}

/** One small square action in a message's action row. */
function ActionButton({
  icon,
  label,
  active = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  active?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={active}
      onClick={onClick}
      className={`grid size-7 place-items-center rounded outline-none transition-colors hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent ${
        active ? "text-accent" : "text-muted"
      }`}
    >
      <Icon name={icon} className="size-4" />
    </button>
  );
}

type Feedback = "up" | "down";
const FEEDBACK_KEY = "rally.message-feedback";

function readFeedback(): Record<string, Feedback> {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(FEEDBACK_KEY) ?? "{}");
    return parsed !== null && typeof parsed === "object" ? (parsed as Record<string, Feedback>) : {};
  } catch {
    return {};
  }
}

function saveFeedback(id: string, value: Feedback | null): void {
  try {
    const all = readFeedback();
    if (value) all[id] = value;
    else delete all[id];
    window.localStorage.setItem(FEEDBACK_KEY, JSON.stringify(all));
  } catch {
    // Feedback is a local nicety; losing it is not an error.
  }
}

/** Rough Markdown → plain text, for pasting a reply somewhere without syntax. */
function plainText(markdown: string): string {
  return markdown
    .replace(/```[\w+-]*\n?/g, "")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/\*\*([^*]*)\*\*/g, "$1")
    .replace(/[*_#>]/g, "")
    .trim();
}

/**
 * The row under a reply: copy, feedback, read-aloud and a menu. Feedback is
 * stored locally (the server has no rating endpoint), and the menu offers the
 * two things that are genuinely useful: quoting the reply and a plain-text copy.
 */
function MessageActions({ message, text }: { message: MessageInfo; text: string }) {
  const [copied, setCopied] = useState(false);
  const [feedback, setFeedback] = useState<Feedback | null>(
    () => readFeedback()[message.id] ?? null,
  );
  const [speaking, setSpeaking] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const canSpeak = typeof window !== "undefined" && "speechSynthesis" in window;

  const copy = (value: string) => {
    void copyText(value).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };
  const rate = (value: Feedback) => {
    const next = feedback === value ? null : value;
    setFeedback(next);
    saveFeedback(message.id, next);
  };
  const speak = () => {
    if (!canSpeak) return;
    if (speaking) {
      window.speechSynthesis.cancel();
      setSpeaking(false);
      return;
    }
    const utterance = new SpeechSynthesisUtterance(plainText(text));
    utterance.onend = () => setSpeaking(false);
    utterance.onerror = () => setSpeaking(false);
    window.speechSynthesis.cancel();
    window.speechSynthesis.speak(utterance);
    setSpeaking(true);
  };
  const quote = () => {
    window.dispatchEvent(new CustomEvent<string>("rally:quote", { detail: text }));
  };

  return (
    <div className="relative flex items-center gap-0.5">
      <ActionButton icon={copied ? "check" : "copy"} label={copied ? "Copied" : "Copy"} onClick={() => copy(text)} />
      <ActionButton icon="thumbsUp" label="Good response" active={feedback === "up"} onClick={() => rate("up")} />
      <ActionButton icon="thumbsDown" label="Bad response" active={feedback === "down"} onClick={() => rate("down")} />
      {canSpeak && (
        <ActionButton
          icon="volume"
          label={speaking ? "Stop reading" : "Read aloud"}
          active={speaking}
          onClick={speak}
        />
      )}
      <ActionButton icon="more" label="More actions" onClick={() => setMenuOpen((open) => !open)} />
      {menuOpen && (
        <>
          <div className="fixed inset-0 z-10" onClick={() => setMenuOpen(false)} />
          <div
            role="menu"
            className="absolute bottom-full left-0 z-20 mb-1 w-44 rounded-lg border border-border bg-raised p-1 shadow-xl"
          >
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                quote();
                setMenuOpen(false);
              }}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-surface"
            >
              Quote in reply
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                copy(plainText(text));
                setMenuOpen(false);
              }}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-surface"
            >
              Copy as plain text
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/** Short label of a tool part: its tool name, else the part type. */
function toolName(part: NonNullable<MessageInfo["content"]>[number]): string {
  const tool = part["tool"];
  if (typeof tool === "string" && tool.length > 0) return tool;
  const name = part["name"];
  return typeof name === "string" && name.length > 0 ? name : part.type;
}

/** Icon for a tool by its name, falling back to a neutral one. */
function toolIcon(name: string): IconName {
  switch (name) {
    case "shell":
      return "terminal";
    case "read":
    case "write":
    case "edit":
    case "patch":
      return "file";
    case "grep":
    case "glob":
      return "search";
    case "webfetch":
      return "globe";
    case "websearch":
      return "search";
    case "task":
    case "subagent":
      return "bot";
    case "todo":
      return "check";
    case "question":
      return "info";
    default:
      return "cube";
  }
}

/** The most useful one-line description of what a tool was asked to do. */
function toolSummary(input: Record<string, unknown> | undefined): string {
  if (!input) return "";
  for (const key of ["command", "path", "filePath", "pattern", "query", "url", "description", "prompt"]) {
    const value = input[key];
    if (typeof value === "string" && value.length > 0) return value;
  }
  return "";
}

/**
 * One tool call: what ran (command or path), whether it succeeded, and its
 * output on demand. Output is only mounted as text, never as HTML, and long
 * output scrolls inside the card instead of stretching the thread.
 */
function ToolCard({ part }: { part: NonNullable<MessageInfo["content"]>[number] }) {
  const name = toolName(part);
  const state = part.state ?? {};
  const input = state.input;
  const output = (state.content ?? [])
    .map((entry) => entry.text ?? "")
    .join("\n")
    .trim();
  const exit = state.metadata?.["exit"];
  const failed = state.status === "error" || (typeof exit === "number" && exit !== 0);
  const running = state.status === "running" || state.status === "pending";
  const summary = toolSummary(input);
  const detail = input ? JSON.stringify(input, null, 2) : "";

  return (
    <details
      className={`group/tool min-w-0 overflow-hidden rounded-lg border bg-canvas/60 ${
        failed ? "border-danger/40" : "border-border/60"
      }`}
    >
      <summary className="flex min-h-7 cursor-pointer select-none items-center gap-2 px-2 py-1 text-3xs text-muted outline-none [&::-webkit-details-marker]:hidden">
        <Icon name={toolIcon(name)} className="size-3 shrink-0" />
        <span className="shrink-0 font-medium text-foreground/80">{name}</span>
        {summary ? (
          <span className="min-w-0 flex-1 truncate font-mono">{summary}</span>
        ) : (
          <span className="flex-1" />
        )}
        {running ? (
          <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-warning" />
        ) : failed ? (
          <Icon name="x" className="size-3 shrink-0 text-danger" />
        ) : (
          <Icon name="check" className="size-3 shrink-0 text-success" />
        )}
        <Icon
          name="chevronDown"
          className="size-3 shrink-0 opacity-60 transition-transform group-open/tool:rotate-180"
        />
      </summary>
      <div className="flex flex-col gap-1.5 border-t border-border/50 px-2 py-1.5">
        {detail && (
          <pre className="max-h-40 overflow-auto rounded bg-surface p-2 font-mono text-11 text-foreground/90">
            {detail}
          </pre>
        )}
        {output && (
          <pre className="max-h-64 overflow-auto whitespace-pre-wrap rounded bg-surface p-2 font-mono text-11 text-foreground/90">
            {output}
          </pre>
        )}
        {!detail && !output && <p className="text-3xs text-muted">No details recorded.</p>}
      </div>
    </details>
  );
}

const MessageRow = memo(function MessageRow({ message }: { message: MessageInfo }) {
  const [expanded, setExpanded] = useState(false);
  if (message.type === "user") {
    const text = message.text ?? "";
    // Long prompts fold so one pasted document does not push the reply away.
    const long = text.length > 600 || text.split("\n").length > 10;
    return (
      <div className="flex justify-end">
        <div
          dir="auto"
          className="min-w-0 max-w-[80%] rounded-2xl border border-border/50 bg-message px-3.5 py-2 text-sm text-foreground"
        >
          <div className="mb-1 flex items-center gap-1">
            {long && (
              <ActionButton
                icon="expand"
                label={expanded ? "Collapse" : "Expand"}
                onClick={() => setExpanded((value) => !value)}
              />
            )}
            <ActionButton icon="copy" label="Copy" onClick={() => void copyText(text)} />
            <span className="ml-auto">
              <MessageTime ms={message.time?.created} />
            </span>
          </div>
          <p className={`whitespace-pre-wrap ${long && !expanded ? "line-clamp-6" : ""}`}>
            {text}
          </p>
        </div>
      </div>
    );
  }
  if (message.type !== "assistant") return null;

  const parts = message.content ?? [];
  const text = assistantText(message);
  const tools = parts.filter((part) => part.type === "tool");
  const reasoning = parts
    .filter((part) => part.type === "reasoning" && typeof part.text === "string" && part.text)
    .map((part) => part.text ?? "");
  // Turns that only ran tools would render as a bare agent label; skip them
  // instead of stacking empty rows.
  if (text.length === 0 && tools.length === 0 && reasoning.length === 0) return null;
  const streaming = message.time?.completed === undefined;

  return (
    <article className="group flex min-w-0 flex-col gap-2">
      {reasoning.map((thought, index) => (
        <details
          key={index}
          className="rounded-lg border border-border/60 bg-canvas/60 px-3 py-2 text-xs text-muted"
        >
          <summary className="cursor-pointer select-none outline-none">Thinking</summary>
          <div className="mt-1.5 border-t border-border/50 pt-1.5">
            <Markdown text={thought} />
          </div>
        </details>
      ))}
      {tools.length > 0 && (
        <div className="flex min-w-0 flex-col gap-1">
          {tools.map((part, index) => (
            <ToolCard key={index} part={part} />
          ))}
        </div>
      )}
      {text.length > 0 && (
        <div dir="auto" className="min-w-0 text-sm leading-relaxed text-foreground">
          <Markdown text={text} />
          {streaming && (
            <span
              aria-hidden="true"
              className="ml-0.5 inline-block h-3.5 w-1.5 translate-y-0.5 animate-pulse rounded-[1px] bg-accent"
            />
          )}
        </div>
      )}
      {text.length > 0 && !streaming && <MessageActions message={message} text={text} />}
    </article>
  );
});

export function Transcript({ messages }: { messages: MessageInfo[] }) {
  const scroller = useRef<HTMLDivElement>(null);
  /** Follow new output only while the reader is already at the bottom. */
  const stick = useRef(true);

  const onScroll = () => {
    const element = scroller.current;
    if (!element) return;
    stick.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
  };

  useEffect(() => {
    const element = scroller.current;
    if (element && stick.current) element.scrollTop = element.scrollHeight;
  }, [messages]);

  return (
    <div
      ref={scroller}
      onScroll={onScroll}
      className="min-h-0 flex-1 overflow-y-auto"
    >
      <div className="mx-auto flex w-full max-w-[var(--chat-content-max-width)] flex-col gap-6 px-6 py-8">
        {messages.map((message) => (
          <MessageRow key={message.id} message={message} />
        ))}
      </div>
    </div>
  );
}
