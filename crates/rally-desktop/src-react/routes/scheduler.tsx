import { createFileRoute, redirect } from "@tanstack/react-router";

/** Scheduler lives in Settings now; old /scheduler links land there. */
export const Route = createFileRoute("/scheduler")({
  beforeLoad: () => {
    throw redirect({
      to: "/settings/$section",
      params: { section: "scheduler" },
      replace: true,
    });
  },
});
