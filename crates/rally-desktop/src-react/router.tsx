import { createRouter, type ErrorComponentProps } from "@tanstack/react-router";
import { useEffect } from "react";

import { log } from "./lib/log";
import { routeTree } from "./routeTree.gen";

/**
 * A route that throws would otherwise leave the reference error screen with no
 * trace anywhere. Log it (it lands in the desktop log file), then offer the
 * two things that actually help: retry the route, or go home.
 */
function RouteError({ error, reset }: ErrorComponentProps) {
  useEffect(() => {
    const message =
      error instanceof Error ? `${error.message}\n${error.stack ?? ""}` : String(error);
    log("error", "router", `route failed: ${message}`);
  }, [error]);
  return (
    <div className="flex h-full min-h-0 flex-col items-center justify-center gap-3 p-6 text-center">
      <p className="text-sm font-medium text-foreground">Something went wrong</p>
      <p className="max-w-md whitespace-pre-wrap text-xs text-muted">{String(error)}</p>
      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={reset}
          className="rounded-md border border-border bg-raised px-3 py-1.5 text-xs text-foreground outline-none hover:bg-surface"
        >
          Try again
        </button>
        <a
          href="/"
          className="rounded-md px-3 py-1.5 text-xs text-muted outline-none hover:text-foreground"
        >
          Back to conversation
        </a>
      </div>
    </div>
  );
}

export const router = createRouter({
  routeTree,
  defaultPreload: "intent",
  defaultPreloadStaleTime: 0,
  defaultErrorComponent: RouteError,
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
