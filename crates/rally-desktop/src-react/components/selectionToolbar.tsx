/**
 * Floating toolbar + context menu for text selected in the transcript
 * (the "Ask ChatGPT"-style popup): Ask about the selection, copy it, or
 * quote it into the composer. Neither Ask nor Quote sends anything; both
 * append a blockquote to the visible composer's draft and focus it.
 *
 * Triggering is deliberately redundant so real and programmatic
 * selections both work: `mouseup`, `keyup` (shift-selection) and a
 * debounced `selectionchange` all re-evaluate the selection. Positioning
 * uses the selection range's bounding rect, which is direction-agnostic,
 * so RTL (Arabic/Darija) selections anchor exactly like LTR ones.
 */
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";

import { copyText } from "../lib/clipboard";
import { Icon } from "./icons";

/** Selections shorter than this (after trimming) get no toolbar. */
export const MIN_SELECTION_LENGTH = 2;

/** Window event the composer listens for: append a quoted selection. */
export const SELECTION_INSERT_EVENT = "rally:selection-insert";

export interface SelectionInsertDetail {
  text: string;
  mode: "ask" | "quote";
}

/** A selection is worth a toolbar when it has real, non-space content. */
export function isUsableSelectionText(text: string): boolean {
  return text.trim().length >= MIN_SELECTION_LENGTH;
}

/** Blockquote form of a selection, one `> ` per line. */
export function formatQuote(text: string): string {
  return text
    .replace(/\r\n?/g, "\n")
    .trim()
    .split("\n")
    .map((line) => (line.length > 0 ? `> ${line}` : ">"))
    .join("\n");
}

/**
 * Append a quoted selection to a draft without clobbering it. Ask leaves
 * a blank line after the quote, cursor there, ready for the follow-up;
 * Quote leaves just a newline. The caret always lands at the very end.
 */
export function buildSelectionInsertion(
  draft: string,
  selection: string,
  mode: "ask" | "quote",
): { text: string; caret: number } {
  const quote = formatQuote(selection);
  const separator =
    draft.length === 0 ? "" : draft.endsWith("\n\n") ? "" : draft.endsWith("\n") ? "\n" : "\n\n";
  const text = draft + separator + quote + (mode === "ask" ? "\n\n" : "\n");
  return { text, caret: text.length };
}

export interface RectLike {
  left: number;
  right: number;
  top: number;
  bottom: number;
  width: number;
}

export interface SizeLike {
  width: number;
  height: number;
}

/**
 * Toolbar position for a selection rect: centered on the selection,
 * clamped into the viewport, above it unless there is no room, in which
 * case it flips below. Pure rect math — direction (RTL/LTR) never
 * enters into it.
 */
export function clampToolbarPosition(
  rect: RectLike,
  toolbar: SizeLike,
  viewport: SizeLike,
  gap = 8,
  margin = 8,
): { left: number; top: number; placement: "above" | "below" } {
  const maxLeft = Math.max(margin, viewport.width - toolbar.width - margin);
  const left = Math.min(
    Math.max(rect.left + rect.width / 2 - toolbar.width / 2, margin),
    maxLeft,
  );
  const aboveTop = rect.top - gap - toolbar.height;
  if (aboveTop >= margin) return { left, top: aboveTop, placement: "above" };
  const belowTop = Math.min(
    rect.bottom + gap,
    Math.max(margin, viewport.height - toolbar.height - margin),
  );
  return { left, top: belowTop, placement: "below" };
}

/** Context-menu position at a point, clamped into the viewport. */
export function clampMenuPosition(
  point: { x: number; y: number },
  menu: SizeLike,
  viewport: SizeLike,
  margin = 8,
): { left: number; top: number } {
  return {
    left: Math.min(Math.max(point.x, margin), Math.max(margin, viewport.width - menu.width - margin)),
    top: Math.min(Math.max(point.y, margin), Math.max(margin, viewport.height - menu.height - margin)),
  };
}

interface SelectionState {
  text: string;
  rect: RectLike;
  mode: "toolbar" | "menu";
  /** Cursor point for the context menu. */
  point?: { x: number; y: number };
}

/** The current selection, when it is usable and inside `container`. */
function readSelection(container: HTMLElement): { text: string; rect: RectLike } | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const text = selection.toString();
  if (!isUsableSelectionText(text)) return null;
  const range = selection.getRangeAt(0);
  const node = range.commonAncestorContainer;
  const element = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
  if (!element || !container.contains(element)) return null;
  // Never for the composer/inputs/editables, the toolbar itself, or a
  // dialog (lightbox) layered over the transcript.
  if (
    element.closest(
      'textarea, input, select, [contenteditable]:not([contenteditable="false"]), [data-selection-toolbar], [role="dialog"]',
    )
  ) {
    return null;
  }
  const rect = range.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return null;
  return {
    text,
    rect: {
      left: rect.left,
      right: rect.right,
      top: rect.top,
      bottom: rect.bottom,
      width: rect.width,
    },
  };
}

export function SelectionToolbar({
  containerRef,
}: {
  containerRef: RefObject<HTMLElement | null>;
}) {
  const [state, setState] = useState<SelectionState | null>(null);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const [copied, setCopied] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const stateRef = useRef<SelectionState | null>(null);
  stateRef.current = state;
  const copiedTimerRef = useRef<number | undefined>(undefined);

  const dismiss = useCallback(() => {
    setState(null);
    setPosition(null);
    setCopied(false);
  }, []);

  const evaluate = useCallback(() => {
    const container = containerRef.current;
    if (!container) return;
    // An open context menu owns the selection until it is dismissed.
    if (stateRef.current?.mode === "menu") return;
    // Focus inside the toolbar (keyboard user) must not collapse it.
    if (rootRef.current?.contains(document.activeElement)) return;
    const found = readSelection(container);
    if (!found) {
      if (stateRef.current) dismiss();
      return;
    }
    setCopied(false);
    setState({ text: found.text, rect: found.rect, mode: "toolbar" });
  }, [containerRef, dismiss]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let debounce: number | undefined;
    const onSelectionChange = () => {
      window.clearTimeout(debounce);
      debounce = window.setTimeout(evaluate, 150);
    };
    const onMouseUp = () => {
      // Let the browser finalize the selection first.
      window.setTimeout(evaluate, 0);
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.shiftKey || event.key.startsWith("Arrow")) onSelectionChange();
    };
    const onMouseDown = (event: MouseEvent) => {
      if (rootRef.current?.contains(event.target as Node)) return;
      if (stateRef.current) dismiss();
    };
    const onScroll = () => {
      if (stateRef.current) dismiss();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !stateRef.current) return;
      const focusInside = rootRef.current?.contains(document.activeElement);
      dismiss();
      if (focusInside) {
        event.preventDefault();
        container.focus();
      }
    };
    const onContextMenu = (event: MouseEvent) => {
      const found = readSelection(container);
      // No usable transcript selection: leave the default menu alone.
      if (!found) return;
      event.preventDefault();
      setCopied(false);
      setState({
        text: found.text,
        rect: found.rect,
        mode: "menu",
        point: { x: event.clientX, y: event.clientY },
      });
    };
    document.addEventListener("selectionchange", onSelectionChange);
    document.addEventListener("mouseup", onMouseUp);
    document.addEventListener("keyup", onKeyUp);
    document.addEventListener("mousedown", onMouseDown);
    document.addEventListener("keydown", onKeyDown);
    // Capture: the transcript scroller does not bubble scroll to window.
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    container.addEventListener("contextmenu", onContextMenu);
    return () => {
      window.clearTimeout(debounce);
      document.removeEventListener("selectionchange", onSelectionChange);
      document.removeEventListener("mouseup", onMouseUp);
      document.removeEventListener("keyup", onKeyUp);
      document.removeEventListener("mousedown", onMouseDown);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
      container.removeEventListener("contextmenu", onContextMenu);
    };
  }, [containerRef, dismiss, evaluate]);

  // Measure the rendered toolbar/menu, then clamp it into the viewport.
  useLayoutEffect(() => {
    if (!state) return;
    const root = rootRef.current;
    if (!root) return;
    const size = { width: root.offsetWidth, height: root.offsetHeight };
    const viewport = { width: window.innerWidth, height: window.innerHeight };
    setPosition(
      state.mode === "menu" && state.point
        ? clampMenuPosition(state.point, size, viewport)
        : clampToolbarPosition(state.rect, size, viewport),
    );
  }, [state]);

  useEffect(
    () => () => {
      window.clearTimeout(copiedTimerRef.current);
    },
    [],
  );

  if (!state) return null;

  const insert = (mode: "ask" | "quote") => {
    window.dispatchEvent(
      new CustomEvent<SelectionInsertDetail>(SELECTION_INSERT_EVENT, {
        detail: { text: state.text, mode },
      }),
    );
    window.getSelection()?.removeAllRanges();
    dismiss();
  };

  const copy = () => {
    void copyText(state.text).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => setCopied(false), 1400);
    });
  };

  // Keep the selection alive while clicking: a mousedown on the toolbar
  // would otherwise collapse it before the click lands. Keyboard focus
  // (Tab) still reaches every button.
  const keepSelection = (event: React.MouseEvent) => event.preventDefault();

  const style = {
    left: position?.left ?? state.rect.left,
    top: position?.top ?? state.rect.top,
    visibility: position ? ("visible" as const) : ("hidden" as const),
  };

  if (state.mode === "menu") {
    const itemClass =
      "flex min-h-7 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-raised focus-visible:bg-raised focus-visible:ring-1 focus-visible:ring-primary";
    return (
      <div
        ref={rootRef}
        data-selection-toolbar="menu"
        role="menu"
        aria-label="Selection actions"
        style={style}
        onMouseDown={keepSelection}
        className="fixed z-40 w-52 rounded-xl border border-border bg-surface p-1 shadow-xl"
      >
        <button type="button" role="menuitem" onClick={copy} className={itemClass}>
          <Icon name={copied ? "check" : "copy"} className="size-3.5 shrink-0 text-muted" />
          {copied ? "Copied" : "Copy"}
        </button>
        <button type="button" role="menuitem" onClick={() => insert("ask")} className={itemClass}>
          <Icon name="spark" className="size-3.5 shrink-0 text-muted" />
          Ask about selection
        </button>
        <button type="button" role="menuitem" onClick={() => insert("quote")} className={itemClass}>
          <Icon name="chat" className="size-3.5 shrink-0 text-muted" />
          Quote
        </button>
      </div>
    );
  }

  return (
    <div
      ref={rootRef}
      data-selection-toolbar="toolbar"
      role="toolbar"
      aria-label="Selection actions"
      style={style}
      onMouseDown={keepSelection}
      className="fixed z-40 flex items-center gap-0.5 rounded-full border border-border bg-surface p-1 shadow-xl"
    >
      <button
        type="button"
        onClick={() => insert("ask")}
        className="flex h-7 items-center gap-1.5 rounded-full bg-accent px-3 text-xs font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-primary"
      >
        <Icon name="spark" className="size-3.5" />
        Ask
      </button>
      <button
        type="button"
        onClick={copy}
        aria-live="polite"
        className="flex h-7 items-center gap-1.5 rounded-full px-2.5 text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-primary"
      >
        <Icon name={copied ? "check" : "copy"} className="size-3.5 text-muted" />
        {copied ? "Copied" : "Copy"}
      </button>
      <button
        type="button"
        onClick={() => insert("quote")}
        className="flex h-7 items-center gap-1.5 rounded-full px-2.5 text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-primary"
      >
        <Icon name="chat" className="size-3.5 text-muted" />
        Quote
      </button>
    </div>
  );
}
