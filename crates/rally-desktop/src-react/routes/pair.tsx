import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/pair")({
  component: lazyRouteComponent(() => import("../pages/PairPage")),
});
