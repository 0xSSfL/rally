import { describe, expect, it } from "vitest";

import { isSettingsSection, sectionLabel, SETTINGS_SECTIONS } from "./settings";

describe("settings catalog", () => {
  it("puts Models in Settings next to Providers, once", () => {
    const slugs = SETTINGS_SECTIONS.map((section) => section.slug);
    expect(slugs.filter((slug) => slug === "models")).toHaveLength(1);
    expect(slugs.indexOf("models")).toBe(slugs.indexOf("providers") + 1);
    expect(isSettingsSection("models")).toBe(true);
    expect(sectionLabel("models")).toBe("Models");
  });

  it("puts Skills and Plugins in Agents & tools, after Models", () => {
    const slugs = SETTINGS_SECTIONS.map((section) => section.slug);
    expect(slugs.indexOf("skills")).toBe(slugs.indexOf("models") + 1);
    expect(slugs.indexOf("plugins")).toBe(slugs.indexOf("skills") + 1);
    for (const slug of ["skills", "plugins"]) {
      expect(isSettingsSection(slug)).toBe(true);
      expect(SETTINGS_SECTIONS.find((section) => section.slug === slug)?.group).toBe(
        "Agents & tools",
      );
    }
    expect(sectionLabel("skills")).toBe("Skills");
    expect(sectionLabel("plugins")).toBe("Plugins");
  });

  it("has one Notifications page in Workspace, after General", () => {
    const slugs = SETTINGS_SECTIONS.map((section) => section.slug);
    expect(slugs.filter((slug) => slug === "notifications")).toHaveLength(1);
    expect(slugs.indexOf("notifications")).toBe(slugs.indexOf("general") + 1);
    expect(isSettingsSection("notifications")).toBe(true);
    expect(sectionLabel("notifications")).toBe("Notifications");
    expect(SETTINGS_SECTIONS.find((s) => s.slug === "notifications")?.group).toBe("Workspace");
  });

  it("has no Features or Functions toggles page", () => {
    expect(SETTINGS_SECTIONS.some((s) => s.slug === "features")).toBe(false);
    expect(SETTINGS_SECTIONS.some((s) => s.slug === "functions")).toBe(false);
    expect(SETTINGS_SECTIONS.some((s) => s.label === "Features")).toBe(false);
    expect(SETTINGS_SECTIONS.some((s) => s.label === "Functions")).toBe(false);
    expect(isSettingsSection("features")).toBe(false);
    expect(isSettingsSection("functions")).toBe(false);
  });
});
