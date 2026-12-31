import { createFileRoute, lazyRouteComponent, redirect } from "@tanstack/react-router";
import { MUSE_BOTS_ENABLED } from "../lib/museBots";

export const Route = createFileRoute("/bots")({
  // Ship gate: mock-transport prototype, dev builds only. Production
  // builds redirect away; there is no fake Bots page in a release.
  beforeLoad: () => {
    if (!MUSE_BOTS_ENABLED) {
      throw redirect({ to: "/" });
    }
  },
  component: lazyRouteComponent(() => import("../pages/MuseBotsPage")),
});
