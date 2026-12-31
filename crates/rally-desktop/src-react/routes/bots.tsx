import { createFileRoute, lazyRouteComponent, redirect } from "@tanstack/react-router";

export const Route = createFileRoute("/bots")({
  // Ship gate: mock-transport prototype, dev builds only. The direct
  // import.meta.env.DEV checks let Rollup drop the page chunk entirely
  // from production bundles; there is no fake Bots page in a release.
  beforeLoad: () => {
    if (!import.meta.env.DEV) {
      throw redirect({ to: "/" });
    }
  },
  component: import.meta.env.DEV
    ? lazyRouteComponent(() => import("../pages/MuseBotsPage"))
    : () => null,
});
