import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/connect-agent")({
  component: lazyRouteComponent(() => import("../pages/ConnectAgentPage")),
});
