/** Floating settings shell: a blurred backdrop over the chat with a centered panel. */
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, type ReactNode } from "react";

import { readSettingsReturn, resolveSettingsCloseTarget } from "../lib/settingsReturn";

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

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [close]);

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
