/** Floating settings shell: a blurred backdrop over the chat with a centered panel. */
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, type ReactNode } from "react";

import { readSettingsReturn, resolveSettingsCloseTarget } from "../lib/settingsReturn";
import { useFocusTrap } from "../lib/useFocusTrap";

/**
 * Return to whatever was on screen before settings opened — the thread
 * the user was reading, not home. The origin is remembered explicitly
 * (lib/settingsReturn.ts, recorded by the root layout on every route
 * change) because `history.back()` is not guaranteed to land there:
 * redirects and replace navigations rewrite the previous entry, and a
 * fresh webview has none. `replace` keeps Settings itself out of the
 * back stack, so Back after closing does not reopen it. A direct entry
 * with nothing remembered closes to the conversation.
 */
export function useCloseSettings() {
  const router = useRouter();
  return useCallback(() => {
    void router.navigate({
      href: resolveSettingsCloseTarget(readSettingsReturn()),
      replace: true,
    });
  }, [router]);
}

export function SettingsModal({ children }: { children: ReactNode }) {
  const close = useCloseSettings();
  const dialogRef = useFocusTrap<HTMLDivElement>();

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // A nested dialog (model picker, confirm) owns Escape first.
        const dialogs = document.querySelectorAll('[aria-modal="true"]');
        if (dialogs[dialogs.length - 1] !== dialogRef.current) return;
        event.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [close, dialogRef]);

  return (
    <div className="fixed inset-0 z-40">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) close();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4 sm:p-6">
        <div
          ref={dialogRef}
          tabIndex={-1}
          role="dialog"
          aria-modal="true"
          aria-label="Settings"
          className="pointer-events-auto flex h-[85vh] max-h-[85vh] w-full max-w-[1100px] flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl outline-none"
        >
          {children}
        </div>
      </div>
    </div>
  );
}
