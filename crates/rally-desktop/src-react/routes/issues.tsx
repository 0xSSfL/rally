import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/issues")({
  component: lazyRouteComponent(() => import("../pages/IssuesPage")),
});
