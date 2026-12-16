import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/connect")({
  component: lazyRouteComponent(() => import("../pages/ConnectPage")),
});
