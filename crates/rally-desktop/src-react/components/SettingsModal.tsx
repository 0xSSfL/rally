/** Floating settings shell: a blurred backdrop over the chat with a centered panel. */
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, type ReactNode } from "react";

/**
 * Return to whatever was on screen before settings opened. Settings is an
 * overlay, so closing it must reveal the previous view; a direct link has no
 * in-app history to step back to and falls back to the conversation.
 */
export function useCloseSettings() {
  const router = useRouter();
  return useCallback(() => {
    if (window.history.length > 1) {
      router.history.back();
    } else {
      void router.navigate({ to: "/" });
    }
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
