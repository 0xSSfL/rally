import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/welcome")({
  component: lazyRouteComponent(() => import("../pages/WelcomePage")),
});
