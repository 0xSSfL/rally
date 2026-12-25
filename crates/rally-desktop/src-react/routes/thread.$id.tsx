import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/thread/$id")({
  component: lazyRouteComponent(() => import("../pages/ThreadPage")),
});
