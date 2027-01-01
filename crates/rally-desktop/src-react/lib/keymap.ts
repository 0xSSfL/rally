/**
 * One table for every keyboard shortcut, in the spirit of upstream's single
 * `Bind` table: dispatch, the command palette, tooltips and Settings ›
 * Keybindings all read from `KEYMAP` instead of repeating key literals.
 *
 * Chords are written as strings: modifiers joined with `+` before the key,
 * e.g. `"mod+k"`, `"mod+shift+comma"`, `"mod+plus"`. `mod` is ⌘ on macOS and
 * Ctrl elsewhere. Dependency-free, so any module can import it.
 */

export type KeyGroup =
  | "General"
  | "Chat"
  | "Navigation"
  | "View"
  | "Terminal"
  | "Zoom";

export interface Keybinding {
  /** Stable command id, e.g. "command-palette". Overrides key on this. */
  id: string;
  /** Default chord; the effective chord may differ (see overrides below). */
  chord: string;
  label: string;
  group: KeyGroup;
  description?: string;
  /**
   * Context expression in the VS Code `when` style: identifiers joined by
   * `&&` / `||`, `!` negation, parentheses. Absent means everywhere.
   * Known contexts: composer, composerSuggestions, dialog, tiles, terminal.
   */
  when?: string;
  /**
   * False when the chord is owned by a surface that does not dispatch
   * through this registry (composer keys, Escape). Settings shows those
   * as fixed with {@link fixedReason} instead of offering a rebind that
   * would silently do nothing.
   */
  remappable?: boolean;
  fixedReason?: string;
  /** Handled but not listed in Settings. */
  unlisted?: boolean;
}

/** The structural subset of KeyboardEvent that matching needs. */
export interface KeyEventLike {
  readonly key: string;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly altKey?: boolean;
  readonly shiftKey?: boolean;
}

/** `mod` means ⌘ on Apple platforms and Ctrl everywhere else. */
const IS_MAC = (() => {
  if (typeof navigator === "undefined") return false;
  const platform = navigator.platform || "";
  const agent = navigator.userAgent || "";
  return /mac|iphone|ipad|ipod/i.test(platform) || /mac os x/i.test(agent);
})();

interface ParsedChord {
  key: string;
  mod: boolean;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
}

/** Logical key names → the `KeyboardEvent.key` values they stand for. */
const KEY_ALIASES: Readonly<Record<string, readonly string[]>> = {
  plus: ["+", "add"],
  equal: ["="],
  minus: ["-", "subtract", "_"],
  comma: [",", "<"],
  period: [".", ">"],
  slash: ["/", "?"],
  semicolon: [";", ":"],
  quote: ["'", '"'],
  bracketleft: ["[", "{"],
  bracketright: ["]", "}"],
  backslash: ["\\", "|"],
  backquote: ["`", "~"],
};

/**
 * Keys whose shifted form is still the same shortcut: "+" is Shift+"=" on most
 * layouts while numpad Add is not shifted, and "_" is Shift+"-". Only these
 * ignore the shift modifier, so `mod+k` never fires on `mod+shift+k`.
 */
const SHIFT_AGNOSTIC_KEYS: ReadonlySet<string> = new Set(["plus", "minus"]);

const KEY_LABELS: Readonly<Record<string, string>> = {
  plus: "+",
  equal: "=",
  minus: "-",
  comma: ",",
  period: ".",
  slash: "/",
  semicolon: ";",
  quote: "'",
  bracketleft: "[",
  bracketright: "]",
  backslash: "\\",
  backquote: "`",
  escape: "Esc",
  space: "Space",
  enter: "Enter",
  tab: "Tab",
  backspace: "Backspace",
  arrowup: "↑",
  arrowdown: "↓",
  arrowleft: "←",
  arrowright: "→",
};

function parseChord(chord: string): ParsedChord | null {
  const parts = chord.toLowerCase().split("+");
  const key = parts.pop();
  if (!key) return null;
  const parsed: ParsedChord = { key, mod: false, ctrl: false, alt: false, shift: false };
  for (const part of parts) {
    switch (part) {
      case "mod":
      case "cmd":
      case "command":
        parsed.mod = true;
        break;
      case "ctrl":
      case "control":
        parsed.ctrl = true;
        break;
      case "alt":
      case "option":
        parsed.alt = true;
        break;
      case "shift":
        parsed.shift = true;
        break;
      default:
        return null;
    }
  }
  return parsed;
}

function capitalize(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/**
 * Whether a keyboard event is exactly the given chord. The key is compared
 * case-insensitively and every modifier must match: no extra Ctrl/Alt/Shift
 * beyond what the chord declares (except Shift for keys like "+" that need it
 * to produce the character at all).
 */
export function matches(event: KeyEventLike, chord: string): boolean {
  const parsed = parseChord(chord);
  if (!parsed) return false;

  const aliases = KEY_ALIASES[parsed.key] ?? [parsed.key];
  if (!aliases.includes(event.key.toLowerCase())) return false;

  const wantCtrl = parsed.ctrl || (parsed.mod && !IS_MAC);
  const wantMeta = parsed.mod && IS_MAC;
  if ((event.ctrlKey === true) !== wantCtrl) return false;
  if ((event.metaKey === true) !== wantMeta) return false;
  if ((event.altKey === true) !== parsed.alt) return false;
  if (!SHIFT_AGNOSTIC_KEYS.has(parsed.key) && (event.shiftKey === true) !== parsed.shift) {
    return false;
  }
  return true;
}

/** Human-readable chord: `⌘K` on macOS, `Ctrl+K` elsewhere. */
export function formatChord(chord: string): string {
  const parsed = parseChord(chord);
  if (!parsed) return chord;
  const key =
    KEY_LABELS[parsed.key] ??
    (parsed.key.length === 1 ? parsed.key.toUpperCase() : capitalize(parsed.key));

  if (IS_MAC) {
    const modifiers = [
      parsed.ctrl ? "⌃" : "",
      parsed.alt ? "⌥" : "",
      parsed.shift ? "⇧" : "",
      parsed.mod ? "⌘" : "",
    ].join("");
    return `${modifiers}${key}`;
  }

  const parts: string[] = [];
  if (parsed.mod || parsed.ctrl) parts.push("Ctrl");
  if (parsed.alt) parts.push("Alt");
  if (parsed.shift) parts.push("Shift");
  parts.push(key);
  return parts.join("+");
}

const MODIFIER_KEYS: ReadonlySet<string> = new Set([
  "control",
  "meta",
  "alt",
  "shift",
  "capslock",
]);

/**
 * The chord string for a pressed key combination, for display in shortcut
 * search ("you pressed Ctrl+K"). Returns null for a bare modifier press,
 * which is the user still building a combination. Ctrl and ⌘ stay distinct
 * on macOS (voice dictation is Ctrl+D there, not ⌘D); elsewhere Ctrl is
 * written as `mod`, matching how the chords below are declared. Matching
 * itself should use {@link matches} on the event, not compare strings.
 */
export function eventChord(event: KeyEventLike): string | null {
  const rawKey = event.key.toLowerCase();
  if (MODIFIER_KEYS.has(rawKey)) return null;
  const key =
    rawKey === " "
      ? "space"
      : rawKey === "," || rawKey === "<"
        ? "comma"
        : rawKey === "." || rawKey === ">"
          ? "period"
          : rawKey === "/" || rawKey === "?"
            ? "slash"
            : rawKey === ";" || rawKey === ":"
              ? "semicolon"
              : rawKey === "'" || rawKey === '"'
                ? "quote"
                : rawKey === "[" || rawKey === "{"
                  ? "bracketleft"
                  : rawKey === "]" || rawKey === "}"
                    ? "bracketright"
                    : rawKey === "\\" || rawKey === "|"
                      ? "backslash"
                      : rawKey === "`" || rawKey === "~"
                        ? "backquote"
        : rawKey === "+" || rawKey === "add"
          ? "plus"
          : rawKey === "="
            ? "equal"
            : rawKey === "-" || rawKey === "_" || rawKey === "subtract"
              ? "minus"
              : rawKey;
  const parts: string[] = [];
  if (event.metaKey) parts.push("mod");
  if (event.ctrlKey) parts.push(IS_MAC ? "ctrl" : "mod");
  if (event.altKey) parts.push("alt");
  // "+" and "-" need Shift on many layouts; showing it would read as a
  // different combination than the one that fired.
  if (event.shiftKey && !SHIFT_AGNOSTIC_KEYS.has(key)) parts.push("shift");
  parts.push(key);
  return parts.join("+");
}

function normalizeSearch(value: string): string {
  return value.toLowerCase().replace(/[\s+_-]+/g, "");
}

/**
 * Filter bindings for Settings › Keybindings search: free text matches the
 * label, description, group and chord (so "ctrl k", "ctrl+k" and "esc"
 * all work), and a captured key press matches by exact combination via
 * {@link matches}. Both filters apply together when both are present.
 */
export function filterKeybindings(
  entries: readonly Keybinding[],
  query: string,
  pressed?: KeyEventLike | null,
): Keybinding[] {
  const tokens = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .map(normalizeSearch)
    .filter((token) => token.length > 0);
  return entries.filter((entry) => {
    if (pressed && !matches(pressed, entry.chord)) return false;
    if (tokens.length === 0) return true;
    const haystack = [
      entry.id,
      entry.when ?? "everywhere",
      entry.label,
      entry.description ?? "",
      entry.group,
      entry.chord,
      formatChord(entry.chord),
      // "esc" is how people search for the Escape key.
      entry.chord.toLowerCase() === "escape" ? "esc" : "",
    ]
      .map(normalizeSearch)
      .join("|");
    return tokens.every((token) => haystack.includes(token));
  });
}

/**
 * Every shortcut the GUI listens for. Dispatch code matches against these
 * chord strings, and Settings › Keybindings renders the same table.
 * Composer submit/newline depends on the submit-mode preference, so those
 * two come from {@link composerBindings} instead of this static table.
 */
export const KEYMAP: readonly Keybinding[] = [
  {
    id: "command-palette",
    chord: "mod+k",
    label: "Command palette",
    group: "General",
    description: "Search commands, projects and threads.",
  },
  {
    id: "close-overlay",
    chord: "Escape",
    remappable: false,
    fixedReason: "Each overlay closes itself on Escape; there is no single dispatcher to remap.",
    label: "Close overlay",
    group: "General",
    description:
      "Dismiss the command palette, Settings, a dialog or an open panel. In the composer it dismisses suggestions or cancels dictation.",
  },
  {
    id: "create-task",
    chord: "mod+enter",
    when: "dialog",
    remappable: false,
    fixedReason: "Handled inside the New task dialog.",
    label: "Create task",
    group: "General",
    description: "In the New task dialog, create the task.",
  },
  {
    id: "toggle-dictation",
    chord: "ctrl+d",
    when: "composer",
    remappable: false,
    fixedReason: "Handled inside the composer.",
    label: "Toggle voice dictation",
    group: "Chat",
    description:
      "In the composer, start or finish dictation (Ctrl on every platform, when voice dictation is available).",
  },
  {
    id: "accept-suggestion",
    chord: "tab",
    when: "composerSuggestions",
    remappable: false,
    fixedReason: "Handled inside the composer suggestion menu.",
    label: "Accept suggestion",
    group: "Chat",
    description:
      "In the composer, accept the highlighted suggestion when the suggestion menu is open.",
  },
  {
    id: "previous-prompt",
    chord: "arrowup",
    when: "composer",
    remappable: false,
    fixedReason: "Handled inside the composer.",
    label: "Previous prompt",
    group: "Chat",
    description:
      "In the composer, recall an earlier prompt (or move up in the suggestion menu).",
  },
  {
    id: "next-prompt",
    chord: "arrowdown",
    when: "composer",
    remappable: false,
    fixedReason: "Handled inside the composer.",
    label: "Next prompt",
    group: "Chat",
    description:
      "In the composer, move forward through recalled prompts (or down in the suggestion menu).",
  },
  {
    id: "toggle-sidebar",
    chord: "mod+b",
    label: "Toggle sidebar",
    group: "View",
    description: "Show or hide the left sidebar.",
  },
  {
    id: "toggle-right-panel",
    chord: "mod+shift+b",
    label: "Toggle right panel",
    group: "View",
    description: "Show or hide the Summary / New tab right panel.",
  },
  {
    id: "tile-focus-next",
    chord: "mod+shift+arrowright",
    label: "Focus next thread tile",
    group: "View",
    when: "tiles",
    description: "Move focus to the next tiled thread (wraps around).",
  },
  {
    id: "tile-focus-previous",
    chord: "mod+shift+arrowleft",
    label: "Focus previous thread tile",
    group: "View",
    when: "tiles",
    description: "Move focus to the previous tiled thread (wraps around).",
  },
  {
    id: "tile-close-focused",
    chord: "mod+shift+w",
    label: "Close focused thread tile",
    group: "View",
    when: "tiles && !terminal",
    description: "Close the focused extra tile. The main thread stays open.",
  },
  {
    id: "toggle-terminal",
    chord: "mod+j",
    label: "Switch chat / terminal focus",
    group: "Terminal",
    description:
      "Open the terminal drawer, or move keyboard focus between the chat composer and the active terminal pane. The drawer stays open.",
  },
  {
    id: "close-terminal-drawer",
    chord: "mod+shift+j",
    label: "Close terminal drawer",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "Close the terminal drawer and return focus to the chat composer. Terminals keep running.",
  },
  {
    id: "terminal-new-tab",
    chord: "mod+shift+t",
    label: "New terminal tab",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, open another terminal tab (its own shell).",
  },
  {
    id: "terminal-split-side",
    chord: "mod+shift+d",
    label: "Split terminal side by side",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, split the active tab into side-by-side panes.",
  },
  {
    id: "terminal-split-stacked",
    chord: "mod+shift+e",
    label: "Split terminal stacked",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, split the active tab into stacked panes.",
  },
  {
    id: "terminal-pane-next",
    chord: "mod+alt+arrowright",
    label: "Focus next terminal pane",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, move focus to the next split pane (wraps). Ctrl+Alt+Down works too.",
  },
  {
    id: "terminal-pane-previous",
    chord: "mod+alt+arrowleft",
    label: "Focus previous terminal pane",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, move focus to the previous split pane (wraps). Ctrl+Alt+Up works too.",
  },
  {
    id: "terminal-close-pane",
    chord: "mod+shift+w",
    label: "Close terminal pane",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description: "In the terminal, close the focused pane (asks first while a process runs).",
  },
  {
    id: "terminal-copy",
    chord: "mod+shift+c",
    label: "Copy terminal selection",
    group: "Terminal",
    when: "terminal",
    remappable: false,
    fixedReason: "Handled by the terminal surface.",
    description:
      "Copy the focused terminal pane's selection. Plain Ctrl+C also copies when text is selected, and interrupts otherwise. In the chat, copy always takes the chat selection.",
  },
  {
    id: "open-settings",
    chord: "mod+comma",
    label: "Open settings",
    group: "Navigation",
    description: "Open the Settings page.",
  },
  {
    id: "open-usage",
    chord: "mod+u",
    label: "Open usage",
    group: "Navigation",
    description: "Open the Usage page.",
  },
  {
    id: "zoom-in",
    chord: "mod+plus",
    label: "Zoom in",
    group: "Zoom",
    description: "Scale the whole workspace up.",
  },
  {
    id: "zoom-in-equal",
    chord: "mod+equal",
    label: "Zoom in (alternate)",
    group: "Zoom",
    description: "The same zoom step on keyboards where + is a separate key.",
  },
  {
    id: "zoom-out",
    chord: "mod+minus",
    label: "Zoom out",
    group: "Zoom",
    description: "Scale the whole workspace down.",
  },
  {
    id: "zoom-reset",
    chord: "mod+0",
    label: "Reset zoom",
    group: "Zoom",
    description: "Return to the default scale.",
  },
];

/**
 * The composer's submit/newline pair for a submit mode (see
 * `getSubmitMode` in lib/prefs.ts; the mode type is spelled out here so
 * this module stays dependency-free). Settings › Keybindings lists these
 * alongside {@link KEYMAP} so the reference always shows the keys that
 * actually send.
 */
export function composerBindings(mode: "enter" | "mod-enter"): Keybinding[] {
  if (mode === "mod-enter") {
    return [
      {
        id: "submit-prompt",
        when: "composer",
        remappable: false,
        fixedReason: "Follows Settings › Chat › Send prompt with.",
        chord: "mod+enter",
        label: "Send prompt",
        group: "Chat",
        description: "In the composer, send the prompt.",
      },
      {
        id: "composer-newline",
        when: "composer",
        remappable: false,
        fixedReason: "Follows Settings › Chat › Send prompt with.",
        chord: "enter",
        label: "New line",
        group: "Chat",
        description: "In the composer, insert a new line without sending.",
      },
    ];
  }
  return [
    {
      id: "submit-prompt",
      chord: "enter",
      label: "Send prompt",
      group: "Chat",
      description: "In the composer, send the prompt.",
    },
    {
      id: "composer-newline",
      chord: "shift+enter",
      label: "New line",
      group: "Chat",
      description: "In the composer, insert a new line without sending.",
    },
  ];
}

const GROUP_ORDER: readonly KeyGroup[] = [
  "General",
  "Chat",
  "Navigation",
  "View",
  "Terminal",
  "Zoom",
];

export interface KeyGroupSection {
  group: KeyGroup;
  entries: Keybinding[];
}

/**
 * The listed bindings grouped for Settings › Keybindings, in display order.
 * Unlisted entries are handled but never shown.
 */
export function byGroup(entries: readonly Keybinding[] = KEYMAP): KeyGroupSection[] {
  const listed = entries.filter((entry) => !entry.unlisted);
  return GROUP_ORDER.flatMap((group) => {
    const grouped = listed.filter((entry) => entry.group === group);
    return grouped.length > 0 ? [{ group, entries: grouped }] : [];
  });
}

// ---------------------------------------------------------------------------
// Remappable commands: persisted overrides over the defaults above.
//
// An override maps a command id to a chord, or to null for "unbound".
// Dispatch sites that own a command call matchesCommand(event, id) instead
// of matching a literal, so a rebind in Settings takes effect immediately
// (the store notifies listeners; matchesCommand reads the live store).
// ---------------------------------------------------------------------------

export const KEYBINDING_OVERRIDES_KEY = "rally.keybindings.v1";
export const KEYBINDINGS_CHANGED_EVENT = "rally:keybindings-changed";

export type KeybindingOverrides = Readonly<Record<string, string | null>>;

const REMAPPABLE_IDS: ReadonlySet<string> = new Set(
  KEYMAP.filter((entry) => entry.remappable !== false).map((entry) => entry.id),
);

/** Canonical chord spelling: modifiers in mod, ctrl, alt, shift order. */
export function normalizeChord(chord: string): string | null {
  const parsed = parseChord(chord.trim());
  if (!parsed || MODIFIER_KEYS.has(parsed.key)) return null;
  const parts: string[] = [];
  if (parsed.mod) parts.push("mod");
  if (parsed.ctrl) parts.push("ctrl");
  if (parsed.alt) parts.push("alt");
  if (parsed.shift) parts.push("shift");
  parts.push(parsed.key);
  return parts.join("+");
}

/**
 * Whether a chord may bind a command. Everywhere/tiles commands need a
 * real modifier (a bare letter would fire while typing) unless the key is
 * Escape or a function key; context commands (composer/dialog) may be bare.
 * Returns an error message, or null when the chord is acceptable.
 */
export function validateChord(chord: string, when?: string): string | null {
  const normalized = normalizeChord(chord);
  if (!normalized) return "That combination cannot be a shortcut.";
  const parsed = parseChord(normalized)!;
  const hasModifier = parsed.mod || parsed.ctrl || parsed.alt;
  const bareSafe = parsed.key === "escape" || /^f\d{1,2}$/.test(parsed.key);
  const needsModifier = when === undefined || when === "tiles";
  if (needsModifier && !hasModifier && !bareSafe) {
    return "Add Ctrl, Cmd or Alt — a bare key would fire while you type.";
  }
  return null;
}

export function parseOverrides(raw: string | null): KeybindingOverrides {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const overrides: Record<string, string | null> = {};
    for (const [id, chord] of Object.entries(parsed as Record<string, unknown>)) {
      if (!REMAPPABLE_IDS.has(id)) continue;
      if (chord === null) overrides[id] = null;
      else if (typeof chord === "string") {
        const normalized = normalizeChord(chord);
        if (normalized) overrides[id] = normalized;
      }
    }
    return overrides;
  } catch {
    return {};
  }
}

let overridesCache: KeybindingOverrides | null = null;
const overrideListeners = new Set<() => void>();

export function getOverrides(): KeybindingOverrides {
  if (overridesCache === null) {
    try {
      overridesCache =
        typeof localStorage === "undefined"
          ? {}
          : parseOverrides(localStorage.getItem(KEYBINDING_OVERRIDES_KEY));
    } catch {
      overridesCache = {};
    }
  }
  return overridesCache;
}

export function subscribeOverrides(listener: () => void): () => void {
  overrideListeners.add(listener);
  return () => overrideListeners.delete(listener);
}

function commitOverrides(next: KeybindingOverrides): void {
  overridesCache = next;
  try {
    if (Object.keys(next).length === 0) localStorage.removeItem(KEYBINDING_OVERRIDES_KEY);
    else localStorage.setItem(KEYBINDING_OVERRIDES_KEY, JSON.stringify(next));
  } catch {
    // Applied for this session even if storage is unavailable.
  }
  for (const listener of overrideListeners) listener();
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(KEYBINDINGS_CHANGED_EVENT));
  }
}

/** Rebind a command (chord), unbind it (null), or restore its default. */
export function setOverride(id: string, chord: string | null | undefined): void {
  if (!REMAPPABLE_IDS.has(id)) return;
  const next = { ...getOverrides() };
  if (chord === undefined) delete next[id];
  else if (chord === null) next[id] = null;
  else {
    const normalized = normalizeChord(chord);
    if (!normalized) return;
    const fallback = KEYMAP.find((entry) => entry.id === id)?.chord;
    // Binding back to the default is just clearing the override.
    if (fallback && normalizeChord(fallback) === normalized) delete next[id];
    else next[id] = normalized;
  }
  commitOverrides(next);
}

export function resetAllOverrides(): void {
  commitOverrides({});
}

/** The chord a command actually listens to, or null when unbound. */
export function chordFor(
  id: string,
  overrides: KeybindingOverrides = getOverrides(),
): string | null {
  if (id in overrides) return overrides[id] ?? null;
  return KEYMAP.find((entry) => entry.id === id)?.chord ?? null;
}

/** Entries with effective chords applied (unbound commands keep chord ""). */
export function effectiveBindings(
  entries: readonly Keybinding[],
  overrides: KeybindingOverrides = getOverrides(),
): Keybinding[] {
  return entries.map((entry) => {
    if (!(entry.id in overrides)) return entry;
    return { ...entry, chord: overrides[entry.id] ?? "" };
  });
}

/** Dispatch helper: does this event fire the (possibly rebound) command? */
export function matchesCommand(
  event: KeyEventLike,
  id: string,
  overrides: KeybindingOverrides = getOverrides(),
): boolean {
  const chord = chordFor(id, overrides);
  return chord !== null && chord !== "" && matches(event, chord);
}

// --- when contexts ----------------------------------------------------------

/**
 * Evaluate a `when` expression against the active contexts. Supports
 * identifiers, `!`, `&&`, `||` and parentheses; absent/empty means
 * everywhere. Unknown syntax evaluates false rather than throwing.
 */
export function evaluateWhen(
  when: string | undefined,
  contexts: ReadonlySet<string> | Readonly<Record<string, boolean>>,
): boolean {
  if (!when || !when.trim()) return true;
  const has = (name: string): boolean =>
    contexts instanceof Set
      ? contexts.has(name)
      : (contexts as Readonly<Record<string, boolean>>)[name] === true;
  const tokens = when.match(/&&|\|\||!|\(|\)|[A-Za-z][\w.-]*/g);
  if (!tokens || tokens.join("").replace(/\s/g, "") !== when.replace(/\s/g, "")) return false;
  const parts: string[] = tokens;
  let index = 0;
  const peek = () => parts[index];
  function parseOr(): boolean {
    let value = parseAnd();
    while (peek() === "||") {
      index += 1;
      const rhs = parseAnd();
      value = value || rhs;
    }
    return value;
  }
  function parseAnd(): boolean {
    let value = parseUnary();
    while (peek() === "&&") {
      index += 1;
      const rhs = parseUnary();
      value = value && rhs;
    }
    return value;
  }
  function parseUnary(): boolean {
    if (peek() === "!") {
      index += 1;
      return !parseUnary();
    }
    if (peek() === "(") {
      index += 1;
      const value = parseOr();
      if (peek() === ")") index += 1;
      return value;
    }
    const name = parts[index];
    index += 1;
    return name ? has(name) : false;
  }
  const result = parseOr();
  return index === parts.length ? result : false;
}

/**
 * Can two `when` contexts be active at the same time? Everywhere overlaps
 * everything; composerSuggestions implies composer; otherwise distinct
 * single contexts are treated as disjoint (composer vs dialog vs tiles —
 * tiles is a layout state that coexists with the composer, so it overlaps
 * composer too).
 */
export function contextsOverlap(a?: string, b?: string): boolean {
  if (!a || !b) return true;
  if (a === b) return true;
  const pair = new Set([a, b]);
  if (pair.has("composer") && pair.has("composerSuggestions")) return true;
  if (pair.has("tiles") && (pair.has("composer") || pair.has("composerSuggestions"))) return true;
  // The terminal drawer overlays the tiled layout, so terminal focus and
  // tiles co-occur; terminal focus itself is disjoint from composer/dialog.
  if (pair.has("terminal") && pair.has("tiles")) return true;
  if (pair.has("terminal")) return false;
  // "tiles && !terminal" is disjoint from "terminal" by construction.
  if ((a?.includes("!terminal") && b === "terminal") || (b?.includes("!terminal") && a === "terminal"))
    return false;
  // Compound expressions: be conservative and call it an overlap.
  if (/[&|!()]/.test(a) || /[&|!()]/.test(b)) return true;
  return false;
}

export interface KeybindingConflict {
  chord: string;
  entries: Keybinding[];
}

/** Same effective chord bound to commands whose contexts can co-occur. */
export function findConflicts(entries: readonly Keybinding[]): KeybindingConflict[] {
  const byChord = new Map<string, Keybinding[]>();
  for (const entry of entries) {
    if (!entry.chord) continue;
    const normalized = normalizeChord(entry.chord);
    if (!normalized) continue;
    const group = byChord.get(normalized) ?? [];
    group.push(entry);
    byChord.set(normalized, group);
  }
  const conflicts: KeybindingConflict[] = [];
  for (const [chord, group] of byChord) {
    if (group.length < 2) continue;
    const clashing = group.filter((entry, i) =>
      group.some((other, j) => i !== j && contextsOverlap(entry.when, other.when)),
    );
    if (clashing.length >= 2) conflicts.push({ chord, entries: clashing });
  }
  return conflicts;
}

/** Commands a candidate chord would clash with, for the rebind flow. */
export function conflictsFor(
  entries: readonly Keybinding[],
  candidateId: string,
  chord: string,
): Keybinding[] {
  const candidate = entries.find((entry) => entry.id === candidateId);
  const normalized = normalizeChord(chord);
  if (!candidate || !normalized) return [];
  return entries.filter(
    (entry) =>
      entry.id !== candidateId &&
      entry.chord !== "" &&
      normalizeChord(entry.chord) === normalized &&
      contextsOverlap(candidate.when, entry.when),
  );
}
