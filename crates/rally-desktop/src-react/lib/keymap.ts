/**
 * One table for every keyboard shortcut, in the spirit of upstream's single
 * `Bind` table: dispatch, the command palette, tooltips and Settings ›
 * Keybindings all read from `KEYMAP` instead of repeating key literals.
 *
 * Chords are written as strings: modifiers joined with `+` before the key,
 * e.g. `"mod+k"`, `"mod+shift+comma"`, `"mod+plus"`. `mod` is ⌘ on macOS and
 * Ctrl elsewhere. Dependency-free, so any module can import it.
 */

export type KeyGroup = "General" | "Navigation" | "View" | "Terminal" | "Zoom";

export interface Keybinding {
  id: string;
  chord: string;
  label: string;
  group: KeyGroup;
  description?: string;
  /** Handled globally but not listed in Settings (e.g. Escape). */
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

/**
 * Every shortcut the GUI listens for. Dispatch code matches against these
 * chord strings, and Settings › Keybindings renders the same table.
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
    label: "Close overlay",
    group: "General",
    description: "Dismiss the command palette or an open panel.",
    unlisted: true,
  },
  {
    id: "toggle-sidebar",
    chord: "mod+b",
    label: "Toggle sidebar",
    group: "View",
    description: "Show or hide the left sidebar.",
  },
  {
    id: "toggle-terminal",
    chord: "mod+j",
    label: "Toggle terminal",
    group: "Terminal",
    description: "Open or close the terminal drawer.",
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

const GROUP_ORDER: readonly KeyGroup[] = ["General", "Navigation", "View", "Terminal", "Zoom"];

export interface KeyGroupSection {
  group: KeyGroup;
  entries: Keybinding[];
}

/**
 * The listed bindings grouped for Settings › Keybindings, in display order.
 * Unlisted entries such as Escape are handled globally but never shown.
 */
export function byGroup(entries: readonly Keybinding[] = KEYMAP): KeyGroupSection[] {
  const listed = entries.filter((entry) => !entry.unlisted);
  return GROUP_ORDER.flatMap((group) => {
    const grouped = listed.filter((entry) => entry.group === group);
    return grouped.length > 0 ? [{ group, entries: grouped }] : [];
  });
}
