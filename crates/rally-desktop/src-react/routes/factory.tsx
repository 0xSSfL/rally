import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/factory")({
  component: lazyRouteComponent(() => import("../pages/FactoryPage")),
});
