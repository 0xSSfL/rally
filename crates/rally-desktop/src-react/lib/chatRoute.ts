/**
 * Which routes are chat surfaces.
 *
 * The workspace chrome — the floating action dock, the unified right
 * panel, and the terminal drawer — belongs to the conversation only:
 * the new-thread home (`/`) and an open thread (`/thread/$id`). Every
 * other page (Settings, Usage, Agents, Issues, Pull requests, Projects,
 * MCP, About, the standalone welcome/connect/pair/guest/agent pages,
 * the /models and /scheduler redirects, and any unknown path) hides
 * all three, so nothing covers, clips, or reserves layout space beside
 * a page that is not a chat. Their open/tab state is untouched while
 * hidden, so returning to a chat route restores them exactly as left.
 *
 * This is deliberately an allowlist of the two chat routes rather than
 * a denylist of non-chat pages: a route added later hides the chrome
 * by default instead of silently inheriting it.
 */
export function isChatRoute(pathname: string): boolean {
  return pathname === "/" || /^\/thread\/[^/]+\/?$/.test(pathname);
}
