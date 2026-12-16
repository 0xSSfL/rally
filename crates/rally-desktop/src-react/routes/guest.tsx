import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/guest")({
  component: lazyRouteComponent(() => import("../pages/GuestPage")),
});
