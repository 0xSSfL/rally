import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/bots")({
  component: lazyRouteComponent(() => import("../pages/MuseBotsPage")),
});
