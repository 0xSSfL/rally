import { useEffect, useRef } from "react";

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Modal focus contract: focus moves into the dialog on open, Tab cycles
 * inside it, and focus returns to the opener on close. Attach the returned
 * ref to the dialog container (give it tabIndex={-1} as the fallback target).
 *
 * The Tab listener lives on window (capture): if the focused control
 * unmounts and focus falls to <body>, the next Tab pulls it back into the
 * innermost open dialog instead of escaping to the background. A nested
 * dialog (with or without its own trap) becomes the effective trap target;
 * a dialog opened over this one from elsewhere (command palette) takes
 * ownership and this trap stands down.
 */
export function useFocusTrap<T extends HTMLElement>(active = true) {
  const ref = useRef<T | null>(null);

  useEffect(() => {
    if (!active) return;
    const container = ref.current;
    if (!container) return;
    const previouslyFocused = document.activeElement as HTMLElement | null;
    const focusablesIn = (root: HTMLElement) =>
      Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (el) => el.offsetParent !== null || el === document.activeElement,
      );
    if (!container.contains(document.activeElement)) {
      const items = focusablesIn(container);
      const preferred =
        container.querySelector<HTMLElement>("[data-focus-first]") ??
        items.find((el) => el.tagName === "INPUT") ??
        items.find(
          (el) => !/^(close|back)\b/i.test(el.getAttribute("aria-label") ?? ""),
        ) ??
        items[0];
      (preferred ?? container).focus();
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Tab") return;
      const dialogs = Array.from(
        document.querySelectorAll<HTMLElement>('[aria-modal="true"]'),
      );
      const innermost = dialogs[dialogs.length - 1];
      // Another dialog opened over this one owns Tab while focus is inside
      // it. If focus fell outside it too (click on its non-focusable area),
      // pull back into it — it may have no trap of its own (SearchDialog).
      if (
        innermost &&
        innermost !== container &&
        !container.contains(innermost)
      ) {
        if (innermost.contains(document.activeElement)) return;
        const items = focusablesIn(innermost);
        event.preventDefault();
        (event.shiftKey ? items[items.length - 1] : items[0])?.focus();
        if (items.length === 0) innermost.focus();
        return;
      }
      const effective =
        innermost && container.contains(innermost) ? innermost : container;
      const items = focusablesIn(effective);
      if (items.length === 0) {
        event.preventDefault();
        effective.focus();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const activeEl = document.activeElement;
      if (!effective.contains(activeEl)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      } else if (event.shiftKey && activeEl === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && activeEl === last) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      previouslyFocused?.focus?.();
    };
  }, [active]);

  return ref;
}
