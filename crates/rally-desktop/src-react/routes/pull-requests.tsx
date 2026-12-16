import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/pull-requests")({
  component: lazyRouteComponent(() => import("../pages/PullRequestsPage")),
});
