import { createFileRoute, redirect } from "@tanstack/react-router";

/**
 * About lives in one place: Settings -> About, inside the floating
 * settings modal. The old standalone full-page About duplicated it, so
 * this route only redirects (deep links keep working).
 */
export const Route = createFileRoute("/about")({
  beforeLoad: () => {
    throw redirect({
      to: "/settings/$section",
      params: { section: "about" },
      replace: true,
    });
  },
});
