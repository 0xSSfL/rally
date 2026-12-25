import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/usage")({
  component: lazyRouteComponent(() => import("../pages/UsagePage")),
});
