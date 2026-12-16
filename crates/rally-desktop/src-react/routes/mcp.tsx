import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/mcp")({
  component: lazyRouteComponent(() => import("../pages/McpPage")),
});
