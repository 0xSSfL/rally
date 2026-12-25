import { createFileRoute, redirect } from "@tanstack/react-router";

/** Models live in Settings now; old /models links land there. */
export const Route = createFileRoute("/models")({
  beforeLoad: () => {
    throw redirect({
      to: "/settings/$section",
      params: { section: "models" },
      replace: true,
    });
  },
});
