/** The settings section catalog, shared by the nav, the palette and the pages. */
import type { IconName } from "../components/icons";

export interface SettingsSection {
  slug: string;
  label: string;
  icon: IconName;
  group: string;
}

export const SETTINGS_SECTIONS: readonly SettingsSection[] = [
  { slug: "general", label: "General", icon: "settings", group: "Workspace" },
  { slug: "appearance", label: "Appearance", icon: "sun", group: "Workspace" },
  { slug: "chat", label: "Chat", icon: "chat", group: "Workspace" },
  { slug: "diffs", label: "Diffs & pull requests", icon: "pull", group: "Workspace" },
  { slug: "keybindings", label: "Keybindings", icon: "command", group: "Workspace" },
  { slug: "voice", label: "Voice", icon: "mic", group: "Workspace" },
  { slug: "snapshots", label: "SnapShots", icon: "circle", group: "Workspace" },
  { slug: "providers", label: "Providers", icon: "bot", group: "Agents & tools" },
  { slug: "threads", label: "Threads", icon: "chat", group: "Agents & tools" },
  { slug: "browser", label: "Browser", icon: "globe", group: "Agents & tools" },
  { slug: "devices", label: "Devices", icon: "smartphone", group: "Connections" },
  { slug: "scheduled", label: "Scheduled tasks", icon: "calendar", group: "Connections" },
  { slug: "projects", label: "Projects", icon: "folder", group: "Connections" },
  { slug: "source-control", label: "Source control & issues", icon: "branch", group: "Connections" },
  { slug: "worktrees", label: "Worktrees", icon: "layers", group: "Connections" },
  { slug: "environments", label: "Environments", icon: "database", group: "Connections" },
  { slug: "sharing", label: "Sharing & access", icon: "share", group: "Connections" },
  { slug: "secrets", label: "Secrets", icon: "key", group: "Connections" },
  { slug: "maintenance", label: "Maintenance", icon: "wrench", group: "System" },
  { slug: "labs", label: "Labs", icon: "flask", group: "System" },
  { slug: "about", label: "About", icon: "info", group: "System" },
  { slug: "archive", label: "Archive", icon: "archive", group: "System" },
  { slug: "diagnostics", label: "Diagnostics", icon: "bolt", group: "System" },
];

export const SETTINGS_GROUPS: readonly string[] = [
  "Workspace",
  "Agents & tools",
  "Connections",
  "System",
];

export function sectionLabel(slug: string): string {
  return SETTINGS_SECTIONS.find((section) => section.slug === slug)?.label ?? "General";
}
