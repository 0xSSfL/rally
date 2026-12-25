import { createFileRoute, lazyRouteComponent } from "@tanstack/react-router";

export const Route = createFileRoute("/settings/$section")({
  component: lazyRouteComponent(() => import("../pages/SettingsSectionPage")),
});
