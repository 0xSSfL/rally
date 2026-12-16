import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/approve-agent")({
  component: lazyRouteComponent(() => import("../pages/ApproveAgentPage")),
});
