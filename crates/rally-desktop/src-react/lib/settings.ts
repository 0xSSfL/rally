/**
 * The settings section catalog, shared by the nav, the palette and the pages.
 *
 * Only sections with real content belong here (audit W2). The previous
 * catalog listed 23 sections; most had no backing behaviour and fell through
 * to a generic fake toggle card. They were removed rather than kept as
 * placeholders — re-add a section when its feature exists. Old links to a
 * removed slug land on the honest "no such section" state in
 * SettingsSectionPage instead of crashing.
 */
import type { IconName } from "../components/icons";

export interface SettingsSection {
  slug: string;
  label: string;
  icon: IconName;
  group: string;
}

export const SETTINGS_SECTIONS: readonly SettingsSection[] = [
  { slug: "general", label: "General", icon: "settings", group: "Workspace" },
  { slug: "notifications", label: "Notifications", icon: "bell", group: "Workspace" },
  { slug: "appearance", label: "Appearance", icon: "sun", group: "Workspace" },
  { slug: "chat", label: "Chat", icon: "chat", group: "Workspace" },
  { slug: "voice", label: "Voice", icon: "mic", group: "Workspace" },
  { slug: "keybindings", label: "Keybindings", icon: "command", group: "Workspace" },
  { slug: "providers", label: "Providers", icon: "bot", group: "Agents & tools" },
  { slug: "models", label: "Models", icon: "cube", group: "Agents & tools" },
  { slug: "skills", label: "Skills", icon: "spark", group: "Agents & tools" },
  { slug: "plugins", label: "Plugins", icon: "plug", group: "Agents & tools" },
  { slug: "permissions", label: "Permissions", icon: "shield", group: "Agents & tools" },
  { slug: "threads", label: "Threads", icon: "chat", group: "Agents & tools" },
  { slug: "scheduler", label: "Scheduler", icon: "calendar", group: "Agents & tools" },
  { slug: "environments", label: "Environments", icon: "globe", group: "Connections" },
  { slug: "projects", label: "Projects", icon: "folder", group: "Connections" },
  { slug: "memory", label: "Memory", icon: "book", group: "Connections" },
  { slug: "about", label: "About", icon: "info", group: "System" },
  { slug: "updates", label: "Updates", icon: "download", group: "System" },
];

export const SETTINGS_GROUPS: readonly string[] = [
  "Workspace",
  "Agents & tools",
  "Connections",
  "System",
];

export function isSettingsSection(slug: string): boolean {
  return SETTINGS_SECTIONS.some((section) => section.slug === slug);
}

export function sectionLabel(slug: string): string {
  return SETTINGS_SECTIONS.find((section) => section.slug === slug)?.label ?? "Settings";
}
