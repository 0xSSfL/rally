import { describe, expect, it } from "vitest";

import {
  configEntryForPlugin,
  configEntryForSkill,
  configEntryToggle,
  disabledPolicyResources,
  filterPlugins,
  filterSkills,
  formatSkillIndexPreview,
  isPluginDisabled,
  isSkillCollectionEntry,
  isSkillDisabled,
  looksLikeExtensions,
  mergeSlashCommands,
  normalizeExtensions,
  normalizeSkillInstallValue,
  parseServerCommand,
  pluginDisplayName,
  pluginEntryHasOptions,
  pluginOutdated,
  pluginSourceLabel,
  pluginStatus,
  pluginTargetWithoutVersion,
  shadowedConfigWarning,
  skillAutoInvoke,
  skillDiscoveryIndexUrl,
  skillSourceLabel,
  truncatePreview,
  validatePluginInstallInput,
  validateSkillInstallInput,
  type PluginLike,
  type SkillLike,
} from "./skillsPlugins";

const SKILLS: SkillLike[] = [
  {
    id: "documents",
    name: "documents",
    description: "Write and revise documents",
    autoinvoke: true,
    path: "/home/me/.config/rally/skills/documents/SKILL.md",
    content: "# Documents",
  },
  {
    id: "code-review",
    name: "code-review",
    description: "Review a diff",
    autoinvoke: false,
    path: "/home/me/project/.rally/skills/code-review/SKILL.md",
  },
];

const PLUGINS: PluginLike[] = [
  {
    id: "core",
    source: { type: "builtin" },
    features: { server: true },
    state: { status: "active" },
  },
  {
    id: "notify",
    source: { type: "package", target: "@acme/notify", version: "1.2.3", outdated: true },
    features: { server: true, gui: true },
    state: { status: "failed", error: "boom" },
  },
  {
    source: { type: "local", path: "/home/me/plugins/local-tool" },
    features: { tui: true },
    state: { status: "active" },
  },
  { source: { type: "sdk" }, state: { status: "active" } },
];

describe("filter", () => {
  it("filters skills by every query token across name/description/path", () => {
    expect(filterSkills(SKILLS, "")).toHaveLength(2);
    expect(filterSkills(SKILLS, "documents").map((s) => s.name)).toEqual(["documents"]);
    expect(filterSkills(SKILLS, "review diff").map((s) => s.name)).toEqual(["code-review"]);
    expect(filterSkills(SKILLS, "nope")).toEqual([]);
  });

  it("filters plugins by name, source, status and outdated", () => {
    expect(filterPlugins(PLUGINS, "notify").map(pluginDisplayName)).toEqual(["notify"]);
    expect(filterPlugins(PLUGINS, "outdated").map(pluginDisplayName)).toEqual(["notify"]);
    expect(filterPlugins(PLUGINS, "failed").map(pluginDisplayName)).toEqual(["notify"]);
    expect(filterPlugins(PLUGINS, "local-tool")).toHaveLength(1);
    expect(filterPlugins(PLUGINS, "builtin")).toHaveLength(1);
  });
});

describe("disabled by policy", () => {
  it("denies skill.use by id only — never by name or path", () => {
    expect(
      isSkillDisabled(SKILLS[0]!, [{ action: "skill.use", resource: "documents", effect: "deny" }]),
    ).toBe(true);
    // Name differs from id: a deny naming the display name does nothing.
    expect(
      isSkillDisabled(
        { id: "doc-v2", name: "documents", path: "/x/documents/SKILL.md" },
        [{ action: "skill.use", resource: "documents", effect: "deny" }],
      ),
    ).toBe(false);
    expect(
      isSkillDisabled(SKILLS[0]!, [
        { action: "skill.use", resource: "/home/me/.config/rally/skills/documents/SKILL.md", effect: "deny" },
      ]),
    ).toBe(false);
    expect(
      isSkillDisabled(SKILLS[0]!, [{ action: "skill.use", resource: "other", effect: "deny" }]),
    ).toBe(false);
    // Only the exact action counts: aliases and wildcard actions do not.
    for (const action of ["shell", "skill", "skills.use", "skill_use", "*", "integration.use"]) {
      expect(
        isSkillDisabled(SKILLS[0]!, [{ action, resource: "documents", effect: "deny" }]),
      ).toBe(false);
    }
    // No id reported: nothing to match, never disabled.
    expect(
      isSkillDisabled({ name: "documents" }, [
        { action: "skill.use", resource: "documents", effect: "deny" },
      ]),
    ).toBe(false);
  });

  it("last matching rule wins, so a later allow/ask re-enables", () => {
    expect(
      isSkillDisabled(SKILLS[0]!, [
        { action: "skill.use", resource: "*", effect: "deny" },
        { action: "skill.use", resource: "documents", effect: "allow" },
      ]),
    ).toBe(false);
    expect(
      isSkillDisabled(SKILLS[0]!, [
        { action: "skill.use", resource: "documents", effect: "allow" },
        { action: "skill.use", resource: "documents", effect: "deny" },
      ]),
    ).toBe(true);
    expect(
      isSkillDisabled(SKILLS[0]!, [
        { action: "skill.use", resource: "doc*", effect: "deny" },
        { action: "skill.use", resource: "documents", effect: "ask" },
      ]),
    ).toBe(false);
  });

  it("denies plugin.use by configured target/path only, version-stripped", () => {
    expect(
      isPluginDisabled(PLUGINS[1]!, [
        { action: "plugin.use", resource: "@acme/notify", effect: "deny" },
      ]),
    ).toBe(true);
    expect(
      isPluginDisabled(PLUGINS[2]!, [
        { action: "plugin.use", resource: "/home/me/plugins/local-tool", effect: "deny" },
      ]),
    ).toBe(true);
    // The deny resource is the version-stripped target.
    expect(
      isPluginDisabled(
        { source: { type: "package", target: "@acme/notify@1.2.3" } },
        [{ action: "plugin.use", resource: "@acme/notify", effect: "deny" }],
      ),
    ).toBe(true);
    // Id and display name never match.
    expect(
      isPluginDisabled(
        { id: "notify", name: "Notify", source: { type: "package", target: "@acme/other" } },
        [{ action: "plugin.use", resource: "notify", effect: "deny" }],
      ),
    ).toBe(false);
    // Built-in/SDK plugins have no configured target and cannot be disabled.
    expect(
      isPluginDisabled(PLUGINS[0]!, [{ action: "plugin.use", resource: "core", effect: "deny" }]),
    ).toBe(false);
    expect(
      isPluginDisabled(PLUGINS[3]!, [{ action: "plugin.use", resource: "*", effect: "deny" }]),
    ).toBe(false);
    expect(isPluginDisabled(PLUGINS[0]!, [])).toBe(false);
    // Absolute paths keep their `@` — it is a folder name, not a version.
    expect(pluginTargetWithoutVersion("/abs/dir@v2/plugin")).toBe("/abs/dir@v2/plugin");
    expect(pluginTargetWithoutVersion("@scope/pkg@2")).toBe("@scope/pkg");
    expect(pluginTargetWithoutVersion("@scope/pkg")).toBe("@scope/pkg");
  });

  it("lists effectively-denied resources for rows after a restart", () => {
    const policies = [
      { action: "skill.use", resource: "documents", effect: "deny" as const },
      { action: "skill.use", resource: "review", effect: "deny" as const },
      { action: "skill.use", resource: "review", effect: "allow" as const },
      { action: "plugin.use", resource: "@acme/notify", effect: "deny" as const },
      { action: "provider.use", resource: "openai", effect: "deny" as const },
    ];
    expect(disabledPolicyResources(policies, "skill")).toEqual(["documents"]);
    expect(disabledPolicyResources(policies, "plugin")).toEqual(["@acme/notify"]);
    // A wildcard deny overridden for one id still denies the rest.
    expect(
      disabledPolicyResources(
        [
          { action: "skill.use", resource: "*", effect: "deny" },
          { action: "skill.use", resource: "documents", effect: "allow" },
        ],
        "skill",
      ),
    ).toEqual(["*"]);
  });
});

describe("source labels and status", () => {
  it("labels skill sources from the path", () => {
    expect(skillSourceLabel(SKILLS[0]!)).toBe("Local folder");
    expect(skillSourceLabel({ name: "x", path: "skill://rally/SKILL.md" })).toBe("Built-in");
    expect(skillSourceLabel({ name: "x", path: "https://example.com/x/SKILL.md" })).toBe(
      "Remote URL",
    );
    // Discovery downloads land in the cache — remote, not a local folder.
    expect(
      skillSourceLabel({
        name: "x",
        path: "/home/me/.cache/rally/skills/abc123/x/SKILL.md",
      }),
    ).toBe("Remote URL");
    expect(skillSourceLabel({ name: "x", source: "builtin" })).toBe("Built-in");
    expect(skillSourceLabel({ name: "x" })).toBe("Installed");
    // The path wins over any source field.
    expect(
      skillSourceLabel({ name: "x", source: "builtin", path: "/home/me/skills/x/SKILL.md" }),
    ).toBe("Local folder");
  });

  it("autoinvoke is on unless explicitly false", () => {
    expect(skillAutoInvoke({ name: "x" })).toBe(true);
    expect(skillAutoInvoke({ name: "x", autoinvoke: true })).toBe(true);
    expect(skillAutoInvoke({ name: "x", autoinvoke: false })).toBe(false);
  });

  it("labels plugin sources", () => {
    expect(pluginSourceLabel(PLUGINS[0]!)).toBe("Built-in");
    expect(pluginSourceLabel(PLUGINS[1]!)).toBe("npm package · @acme/notify@1.2.3");
    expect(pluginSourceLabel(PLUGINS[2]!)).toBe("Local · /home/me/plugins/local-tool");
    expect(pluginSourceLabel(PLUGINS[3]!)).toBe("SDK");
  });

  it("reads generated Plugin.State, including the failed error", () => {
    expect(pluginStatus(PLUGINS[0]!)).toEqual({ status: "active" });
    expect(pluginStatus(PLUGINS[1]!)).toEqual({ status: "failed", error: "boom" });
    expect(pluginStatus({ state: { type: "failed", error: "old shape" } })).toEqual({
      status: "failed",
      error: "old shape",
    });
    expect(pluginStatus({})).toEqual({ status: "unknown", error: undefined });
    expect(pluginOutdated(PLUGINS[1]!)).toBe(true);
    expect(pluginOutdated(PLUGINS[0]!)).toBe(false);
  });
});

describe("extensions normalization and config matching", () => {
  it("normalizes string/object entries and policy rows", () => {
    expect(
      normalizeExtensions({
        skills: ["/home/me/skills/documents", { path: "https://example.com/review" }, ""],
        plugins: [
          "@acme/notify",
          { package: "obj-plugin", hasOptions: true },
          { package: "plain-plugin" },
          { target: "/home/me/plugins/local-tool" },
        ],
        policies: [
          { action: "skill.use", resource: "documents", effect: "deny" },
          // Not the exact wire shape: no phantom deny is invented.
          { action: "plugin.use", resource: "x", deny: true },
          { action: "skill.use", effect: "deny" },
          { nope: true },
        ],
        configFile: "/home/me/.config/rally/rally.json",
        shadowedByJsonc: true,
      }),
    ).toEqual({
      skills: ["/home/me/skills/documents", "https://example.com/review"],
      plugins: ["@acme/notify", "obj-plugin", "plain-plugin", "/home/me/plugins/local-tool"],
      policies: [{ action: "skill.use", resource: "documents", effect: "deny" }],
      // hasOptions survives normalization so remove can disclose it.
      pluginHasOptions: ["obj-plugin"],
      configFile: "/home/me/.config/rally/rally.json",
      shadowedByJsonc: true,
    });
    expect(normalizeExtensions(null)).toEqual({
      skills: [],
      plugins: [],
      policies: [],
      pluginHasOptions: [],
      configFile: undefined,
      shadowedByJsonc: false,
    });
    // An empty object is not extensions state (getExtensions throws on it,
    // so install/remove render unavailable instead of phantom-empty).
    expect(looksLikeExtensions({})).toBe(false);
    expect(looksLikeExtensions(null)).toBe(false);
    expect(looksLikeExtensions({ skills: [], plugins: [], policies: [] })).toBe(true);
    // POST outcome: changed:false (deduplicated no-op) must survive
    // normalization so the GUI does not claim a change happened.
    expect(normalizeExtensions({ skills: [], changed: false }).changed).toBe(false);
    expect(normalizeExtensions({ skills: [], changed: true }).changed).toBe(true);
    expect(normalizeExtensions({ skills: [] }).changed).toBeUndefined();
  });

  it("surfaces the rally.jsonc shadow warning and hasOptions disclosure", () => {
    expect(shadowedConfigWarning({ shadowedByJsonc: false })).toBeNull();
    expect(shadowedConfigWarning(null)).toBeNull();
    const warning = shadowedConfigWarning({
      configFile: "/home/me/.config/rally/rally.json",
      shadowedByJsonc: true,
    });
    expect(warning).toContain("rally.jsonc");
    expect(warning).toContain("/home/me/.config/rally/rally.json");
    expect(warning).toMatch(/may not be the ones in effect/);
    const info = normalizeExtensions({
      plugins: [{ package: "obj-plugin", hasOptions: true }, "plain"],
    });
    expect(pluginEntryHasOptions(info, "obj-plugin")).toBe(true);
    expect(pluginEntryHasOptions(info, "-obj-plugin")).toBe(true);
    expect(pluginEntryHasOptions(info, "plain")).toBe(false);
    expect(pluginEntryHasOptions(null, "obj-plugin")).toBe(false);
  });

  it("matches config entries exactly — no segment or parent matching", () => {
    // The skill's own folder is its install.
    expect(
      configEntryForSkill(SKILLS[0]!, ["/home/me/.config/rally/skills/documents"]),
    ).toBe("/home/me/.config/rally/skills/documents");
    expect(
      configEntryForSkill(SKILLS[0]!, ["/home/me/.config/rally/skills/documents/"]),
    ).toBe("/home/me/.config/rally/skills/documents/");
    // A parent/collection folder is not this skill's install, even though
    // the skill lives below it and its name is a path segment.
    expect(configEntryForSkill(SKILLS[0]!, ["/home/me/.config/rally/skills"])).toBeUndefined();
    expect(configEntryForSkill(SKILLS[1]!, ["https://example.com/skills/code-review"])).toBeUndefined();
    expect(configEntryForSkill(SKILLS[0]!, ["documents"])).toBeUndefined();
    expect(configEntryForSkill(SKILLS[0]!, ["/somewhere/else"])).toBeUndefined();
    // Plugins: same package (version aside) or exact local path.
    expect(configEntryForPlugin(PLUGINS[1]!, ["@acme/notify@1.0.0"])).toBe("@acme/notify@1.0.0");
    expect(configEntryForPlugin(PLUGINS[1]!, ["@acme/notify"])).toBe("@acme/notify");
    expect(configEntryForPlugin(PLUGINS[2]!, ["/home/me/plugins/local-tool"])).toBe(
      "/home/me/plugins/local-tool",
    );
    expect(configEntryForPlugin(PLUGINS[2]!, ["/home/me/plugins"])).toBeUndefined();
    expect(configEntryForPlugin(PLUGINS[0]!, ["@acme/notify"])).toBeUndefined();
    // Id alone never matches a config entry.
    expect(
      configEntryForPlugin(
        { id: "notify", source: { type: "package", target: "@acme/other" } },
        ["notify"],
      ),
    ).toBeUndefined();
    // `-name` is the disabled-entry marker for the same install.
    expect(configEntryForPlugin(PLUGINS[1]!, ["-@acme/notify"])).toBe("-@acme/notify");
  });

  it("matches ~/ and relative entries by path suffix", () => {
    // ~/ expands against home in the loader; the GUI matches the suffix.
    expect(configEntryForSkill(SKILLS[0]!, ["~/.config/rally/skills/documents"])).toBe(
      "~/.config/rally/skills/documents",
    );
    expect(configEntryForSkill(SKILLS[0]!, ["~/other/documents"])).toBeUndefined();
    expect(
      configEntryForSkill(
        { name: "x", path: "/home/me/skills/documents/SKILL.md" },
        ["~/skills/documents"],
      ),
    ).toBe("~/skills/documents");
    expect(
      configEntryForSkill(
        { name: "x", path: "/home/me/skills/my skill/SKILL.md" },
        ["~/skills/my skill", "~/skills/other"],
      ),
    ).toBe("~/skills/my skill");
    // Relative entries resolve against the location directory.
    expect(configEntryForSkill(SKILLS[1]!, ["./.rally/skills/code-review"])).toBe(
      "./.rally/skills/code-review",
    );
    expect(configEntryForSkill(SKILLS[1]!, ["../skills/code-review"])).toBe(
      "../skills/code-review",
    );
    expect(configEntryForSkill(SKILLS[1]!, ["skills/code-review"])).toBe("skills/code-review");
    expect(configEntryForSkill(SKILLS[1]!, ["./code-review"])).toBe("./code-review");
    // A bare name is not a path entry, and a wrong suffix does not match.
    expect(configEntryForSkill(SKILLS[1]!, ["code-review"])).toBeUndefined();
    expect(configEntryForSkill(SKILLS[1]!, ["./other/code-review"])).toBeUndefined();
    expect(configEntryForSkill(SKILLS[0]!, ["~/skills"])).toBeUndefined();
    // Windows separators in the entry match a forward-slash loaded path.
    expect(
      configEntryForSkill(
        { name: "x", path: "C:/Users/me/skills/documents/SKILL.md" },
        ["~\\skills\\documents"],
      ),
    ).toBe("~\\skills\\documents");
    // Plugins: ~/relative/file entries match the local path by suffix.
    expect(configEntryForPlugin(PLUGINS[2]!, ["~/plugins/local-tool"])).toBe(
      "~/plugins/local-tool",
    );
    expect(configEntryForPlugin(PLUGINS[2]!, ["./plugins/local-tool"])).toBe(
      "./plugins/local-tool",
    );
    expect(configEntryForPlugin(PLUGINS[2]!, ["plugins/local-tool"])).toBe(
      "plugins/local-tool",
    );
    expect(configEntryForPlugin(PLUGINS[2]!, ["-~/plugins/local-tool"])).toBe(
      "-~/plugins/local-tool",
    );
    expect(configEntryForPlugin(PLUGINS[2]!, ["./other/local-tool"])).toBeUndefined();
    expect(configEntryForPlugin(PLUGINS[2]!, ["local-tool"])).toBeUndefined();
  });

  it("recognizes collection entries so they do not warn forever", () => {
    // Discovery URLs are always collections, http as well as https.
    expect(isSkillCollectionEntry("https://example.com/skills", [])).toBe(true);
    expect(isSkillCollectionEntry("http://example.com/skills", [])).toBe(true);
    expect(isSkillCollectionEntry("http://example.com/skills/index.json", [])).toBe(true);
    // An unloaded skill/skills folder is a collection root, not one skill.
    expect(isSkillCollectionEntry("/home/me/skills", [])).toBe(true);
    expect(isSkillCollectionEntry("~/skills", [])).toBe(true);
    expect(isSkillCollectionEntry("./skills", [])).toBe(true);
    expect(isSkillCollectionEntry("/home/me/.config/rally/skill", [])).toBe(true);
    // A folder with a loaded skill strictly below it is a collection.
    expect(isSkillCollectionEntry("/home/me/.config/rally/skills", SKILLS)).toBe(true);
    // The skill's own folder is a single-skill entry.
    expect(
      isSkillCollectionEntry("/home/me/.config/rally/skills/documents", SKILLS),
    ).toBe(false);
    // Nothing loaded below it yet: not known to be a collection.
    expect(isSkillCollectionEntry("/home/me/new-skills", SKILLS)).toBe(false);
    // ~/relative collection roots match loaded skills below them by suffix.
    expect(
      isSkillCollectionEntry("~/pack", [
        { name: "x", path: "/home/me/pack/documents/SKILL.md" },
      ]),
    ).toBe(true);
    expect(
      isSkillCollectionEntry("./pack", [
        { name: "x", path: "/home/me/project/pack/documents/SKILL.md" },
      ]),
    ).toBe(true);
  });

  it("toggles config-only rows by skill id / plugin entry", () => {
    expect(configEntryToggle("plugin", "@acme/notify@1.0.0", [])).toEqual({
      value: "@acme/notify@1.0.0",
      marker: false,
      policyDenied: false,
      disabled: false,
    });
    expect(
      configEntryToggle("plugin", "@acme/notify@1.0.0", [
        { action: "plugin.use", resource: "@acme/notify", effect: "deny" },
      ])?.disabled,
    ).toBe(true);
    expect(configEntryToggle("plugin", "-@acme/notify", [])).toEqual({
      value: "@acme/notify",
      marker: true,
      policyDenied: false,
      disabled: true,
    });
    // Marker AND deny policy: both must be lifted to enable.
    expect(
      configEntryToggle("plugin", "-@acme/notify", [
        { action: "plugin.use", resource: "@acme/notify", effect: "deny" },
      ]),
    ).toEqual({
      value: "@acme/notify",
      marker: true,
      policyDenied: true,
      disabled: true,
    });
    // Single-skill folder: the id is the folder name.
    expect(configEntryToggle("skill", "/home/me/skills/documents", [], [])).toEqual({
      value: "documents",
      policyDenied: false,
      disabled: false,
    });
    expect(
      configEntryToggle("skill", "/home/me/skills/documents", [
        { action: "skill.use", resource: "documents", effect: "deny" },
      ])?.disabled,
    ).toBe(true);
    // Collections have no single id to toggle — including an unloaded
    // collection folder, which must not toggle a phantom "skills" id.
    expect(configEntryToggle("skill", "https://example.com/skills", [], [])).toBeNull();
    expect(configEntryToggle("skill", "http://example.com/skills", [], [])).toBeNull();
    expect(configEntryToggle("skill", "/home/me/skills", [], [])).toBeNull();
    expect(configEntryToggle("skill", "~/skills", [], [])).toBeNull();
    expect(configEntryToggle("skill", "./skills", [], [])).toBeNull();
    expect(
      configEntryToggle("skill", "/home/me/.config/rally/skills", [], SKILLS),
    ).toBeNull();
  });
});

describe("install validation", () => {
  it("accepts skill folders (absolute, ~/, relative) and http(s) discovery URLs", () => {
    expect(validateSkillInstallInput("/home/me/skills/x")).toBeNull();
    expect(validateSkillInstallInput("~/skills/x")).toBeNull();
    expect(validateSkillInstallInput("./skills/x")).toBeNull();
    expect(validateSkillInstallInput("../skills/x")).toBeNull();
    expect(validateSkillInstallInput("skills/x")).toBeNull();
    expect(validateSkillInstallInput("https://example.com/x")).toBeNull();
    // http discovery is a real loader source, not just https.
    expect(validateSkillInstallInput("http://example.com/x")).toBeNull();
    expect(validateSkillInstallInput("")).not.toBeNull();
    expect(validateSkillInstallInput("ftp://example.com/x")).toMatch(/http\(s\)/);
    expect(validateSkillInstallInput("file:///home/me/skills/x")).toMatch(/http\(s\)/);
  });

  it("mirrors the backend value rules: spaces/backslash/?/# allowed, no charset ban", () => {
    // Paths with spaces, backslashes and parentheses are legitimate
    // config values (JSON strings, never a shell).
    expect(validateSkillInstallInput("/home/me/my skills/review")).toBeNull();
    expect(validateSkillInstallInput("~/skills (copy)")).toBeNull();
    expect(validateSkillInstallInput("./my skills/review")).toBeNull();
    expect(validateSkillInstallInput("C:\\Users\\me\\my skill")).toBeNull();
    expect(validatePluginInstallInput("C:\\Users\\me\\my plugin")).toBeNull();
    expect(validatePluginInstallInput("/home/me/my plugins/x")).toBeNull();
    expect(validatePluginInstallInput("./my plugins/x")).toBeNull();
    // URL query/fragment and path ?/# are allowed.
    expect(validateSkillInstallInput("https://example.com/skills?pack=1#top")).toBeNull();
    expect(validateSkillInstallInput("http://example.com/skills?pack=1")).toBeNull();
    expect(validateSkillInstallInput("/home/me/skills/x#1")).toBeNull();
    expect(validatePluginInstallInput("/home/me/plugins/x?y")).toBeNull();
    // No charset ban beyond the backend rules.
    expect(validateSkillInstallInput("/home/me/skills/x [v2]!")).toBeNull();
    // Backend refusals still refuse: control chars, leading marker, cap.
    expect(validateSkillInstallInput("/home/me/skills/a\nb")).toMatch(/control/);
    expect(validatePluginInstallInput("a\tb")).toMatch(/control/);
    expect(validateSkillInstallInput("-marked")).toMatch(/disabled-entry marker/);
    expect(validatePluginInstallInput("-marked")).toMatch(/disabled-entry marker/);
    expect(validateSkillInstallInput("a".repeat(1024))).toBeNull();
    expect(validateSkillInstallInput("a".repeat(1025))).toMatch(/1024/);
    expect(validatePluginInstallInput("a".repeat(1025))).toMatch(/1024/);
  });

  it("accepts npm packages (incl. semver ranges) and local plugin paths only", () => {
    expect(validatePluginInstallInput("@acme/notify")).toBeNull();
    expect(validatePluginInstallInput("notify@1.2.3")).toBeNull();
    expect(validatePluginInstallInput("@acme/notify@^1.2.3")).toBeNull();
    expect(validatePluginInstallInput("notify@^1")).toBeNull();
    expect(validatePluginInstallInput("notify@~1.2")).toBeNull();
    expect(validatePluginInstallInput("notify@>=1.2.3")).toBeNull();
    expect(validatePluginInstallInput("notify@1.x")).toBeNull();
    expect(validatePluginInstallInput("notify@latest")).toBeNull();
    expect(validatePluginInstallInput("/home/me/plugins/x")).toBeNull();
    expect(validatePluginInstallInput("./plugins/x")).toBeNull();
    expect(validatePluginInstallInput("~/plugins/x")).toBeNull();
    expect(validatePluginInstallInput("plugins/x")).toBeNull();
    expect(validatePluginInstallInput("file:///home/me/plugins/x")).toBeNull();
    expect(validatePluginInstallInput("https://example.com/x")).toMatch(/npm package or a local path/);
    expect(validatePluginInstallInput("http://example.com/x")).toMatch(/npm package or a local path/);
    expect(validatePluginInstallInput("not a package")).not.toBeNull();
  });
});

describe("slash command merge", () => {
  it("keeps local commands winning over same-named server commands", () => {
    const merged = mergeSlashCommands(
      [
        { name: "skills", hint: "Manage skills" },
        { name: "plugins", hint: "Manage plugins" },
      ],
      [
        { name: "skills", description: "Server skills" },
        { name: "/deploy", description: "Deploy the app" },
        { name: "deploy", description: "duplicate" },
      ],
    );
    expect(merged).toEqual([
      { name: "skills", hint: "Manage skills" },
      { name: "plugins", hint: "Manage plugins" },
      { name: "deploy", hint: "Deploy the app", server: true },
    ]);
  });
});

describe("skill install preview", () => {
  it("previews a discovery base URL through its index.json", () => {
    expect(skillDiscoveryIndexUrl("https://example.com/skills")).toBe(
      "https://example.com/skills/index.json",
    );
    expect(skillDiscoveryIndexUrl("https://example.com/skills/")).toBe(
      "https://example.com/skills/index.json",
    );
    expect(skillDiscoveryIndexUrl("https://example.com/skills/index.json")).toBe(
      "https://example.com/skills/index.json",
    );
    expect(skillDiscoveryIndexUrl("http://example.com/skills")).toBe(
      "http://example.com/skills/index.json",
    );
    // Install saves the same normalized base preview derives, so the
    // loader fetches {base}/index.json — never index.json/index.json.
    expect(normalizeSkillInstallValue("https://example.com/skills/index.json")).toBe(
      "https://example.com/skills",
    );
    expect(normalizeSkillInstallValue("https://example.com/skills/")).toBe(
      "https://example.com/skills",
    );
    expect(normalizeSkillInstallValue("https://example.com/skills")).toBe(
      "https://example.com/skills",
    );
    expect(normalizeSkillInstallValue("http://example.com/index.json?pack=1#top")).toBe(
      "http://example.com?pack=1#top",
    );
    expect(skillDiscoveryIndexUrl("https://example.com/skills/index.json?pack=1")).toBe(
      "https://example.com/skills/index.json?pack=1",
    );
    // Local paths are saved as entered.
    expect(normalizeSkillInstallValue("./my skills/review")).toBe("./my skills/review");
    expect(normalizeSkillInstallValue("~/skills/x")).toBe("~/skills/x");
    const preview = formatSkillIndexPreview({
      skills: [
        { name: "review", version: "1.2", files: ["SKILL.md", "refs/a.md"] },
        { name: "deploy", files: ["SKILL.md"] },
        { nope: true },
      ],
    });
    expect(preview?.count).toBe(2);
    expect(preview?.truncated).toBe(false);
    expect(preview?.text).toContain("**review** (1.2)");
    expect(preview?.text).toContain("`refs/a.md`");
    expect(formatSkillIndexPreview({ nope: true })).toBeNull();
    expect(formatSkillIndexPreview(null)).toBeNull();
  });

  it("discloses preview truncation", () => {
    expect(truncatePreview("abc", 10)).toEqual({ text: "abc", truncated: false });
    expect(truncatePreview("abcdefghij", 4)).toEqual({ text: "abcd", truncated: true });
    const many = formatSkillIndexPreview({
      skills: Array.from({ length: 101 }, (_, i) => ({ name: `s${i}`, files: ["SKILL.md"] })),
    });
    expect(many?.truncated).toBe(true);
    expect(many?.text).toContain("more skills");
  });
});

describe("server command invocation", () => {
  it("parses only known server commands at the draft start", () => {
    const known = new Set(["init", "review"]);
    expect(parseServerCommand("/init", known)).toEqual({ name: "init", text: "" });
    expect(parseServerCommand("/review the diff please", known)).toEqual({
      name: "review",
      text: "the diff please",
    });
    expect(parseServerCommand("/unknown thing", known)).toBeNull();
    expect(parseServerCommand("please /init", known)).toBeNull();
    expect(parseServerCommand("/init", new Set())).toBeNull();
    expect(parseServerCommand("hello", known)).toBeNull();
  });
});
