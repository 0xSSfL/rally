import { describe, expect, it } from "vitest";

import type { CustomProvider } from "./customModels";
import {
  accountLabels,
  accountProviderId,
  authBadges,
  buildAccountSavePayload,
  buildRenameCustomAccountPayload,
  customAccountProviderId,
  customProviderId,
  defaultSelectedModelIds,
  mergeDiscoveredModels,
  mergeProviders,
  nextAccountLabel,
  parseIntegrations,
  parseOAuthAttempt,
  parseOAuthAttemptStatus,
  parseProviderCatalog,
  pinModelKeys,
  providerInitials,
  searchModels,
  searchProviders,
  selectAllModelIds,
  selectedModels,
  standaloneCustomProviders,
  toggleModelId,
  type CatalogModel,
} from "./providerCatalog";

const catalogPayload = {
  providers: [
    {
      providerId: "anthropic",
      name: "Anthropic",
      baseUrl: "https://api.anthropic.com/v1",
      package: "@ai-sdk/anthropic",
      env: ["ANTHROPIC_API_KEY"],
      models: [
        {
          modelId: "claude-sonnet",
          name: "Claude Sonnet",
          context: 200000,
          output: 8192,
          tools: true,
          imageInput: true,
          imageOutput: false,
          disabled: false,
        },
        { modelId: "claude-old", name: "Claude Old", disabled: true },
      ],
    },
    {
      providerId: "openai",
      name: "OpenAI",
      baseUrl: "https://api.openai.com/v1",
      env: ["OPENAI_API_KEY"],
      models: [{ modelId: "gpt-x", name: "GPT X", tools: true }],
    },
    { providerId: "openai", name: "dupe — dropped", models: [] },
    { name: "no id — dropped", models: [] },
    "garbage",
  ],
};

const integrationsPayload = [
  {
    id: "openai",
    name: "OpenAI",
    methods: [
      { type: "oauth", id: "chatgpt", label: "ChatGPT Plus/Pro" },
      { type: "key", label: "API key" },
      { type: "env", names: ["OPENAI_API_KEY"] },
      { type: "bogus" },
    ],
    connections: [
      { type: "credential", id: "cred-1", label: "Account 1", method: "oauth" },
      { type: "credential", id: "cred-2", label: "Work", method: "key" },
      { type: "env", name: "OPENAI_API_KEY" },
    ],
  },
  {
    id: "github-copilot",
    name: "GitHub Copilot",
    methods: [{ type: "oauth", id: "device", label: "Device flow" }],
    connections: [],
  },
];

function customAccountProvider(patch: Partial<CustomProvider> = {}): CustomProvider {
  return {
    providerId: "anthropic-account-1",
    providerName: "Anthropic · Account 1",
    baseUrl: "",
    canonicalProviderId: "anthropic",
    accountLabel: "Account 1",
    hasApiKey: true,
    models: [
      {
        modelId: "claude-sonnet",
        name: "Claude Sonnet",
        context: 200000,
        tools: true,
        imageInput: true,
        imageOutput: false,
        disabled: false,
      },
    ],
    ...patch,
  };
}

describe("parseProviderCatalog", () => {
  it("parses services/models, dedupes and drops malformed rows", () => {
    const rows = parseProviderCatalog(catalogPayload);
    expect(rows.map((row) => row.providerId)).toEqual(["anthropic", "openai"]);
    expect(rows[0].baseUrl).toBe("https://api.anthropic.com/v1");
    expect(rows[0].package).toBe("@ai-sdk/anthropic");
    expect(rows[0].env).toEqual(["ANTHROPIC_API_KEY"]);
    expect(rows[0].models[0]).toEqual({
      modelId: "claude-sonnet",
      name: "Claude Sonnet",
      context: 200000,
      output: 8192,
      tools: true,
      imageInput: true,
      imageOutput: false,
      disabled: false,
    });
    expect(rows[0].models[1].disabled).toBe(true);
    expect(rows[0].models[1].tools).toBe(false);
  });

  it("returns [] for malformed payloads and never surfaces a key", () => {
    expect(parseProviderCatalog(null)).toEqual([]);
    expect(parseProviderCatalog({ providers: "nope" })).toEqual([]);
    const rows = parseProviderCatalog({
      providers: [{ providerId: "x", name: "X", apiKey: "sk-secret", models: [] }],
    });
    expect(JSON.stringify(rows)).not.toContain("sk-secret");
  });
});

describe("parseIntegrations", () => {
  it("parses methods and connections, dropping unknown method types", () => {
    const rows = parseIntegrations(integrationsPayload);
    expect(rows).toHaveLength(2);
    expect(rows[0].methods.map((method) => method.type)).toEqual(["oauth", "key", "env"]);
    expect(rows[0].methods[0]).toEqual({
      type: "oauth",
      id: "chatgpt",
      label: "ChatGPT Plus/Pro",
      names: [],
    });
    expect(rows[0].connections).toHaveLength(3);
    expect(parseIntegrations({})).toEqual([]);
    expect(parseIntegrations(null)).toEqual([]);
  });
});

describe("mergeProviders", () => {
  const merged = mergeProviders(
    parseProviderCatalog(catalogPayload),
    parseIntegrations(integrationsPayload),
    [
      customAccountProvider(),
      customAccountProvider({
        providerId: "my-gateway-account-1",
        providerName: "My Gateway · Account 1",
        canonicalProviderId: undefined,
      }),
      customAccountProvider({
        providerId: "orphan-account-1",
        providerName: "Orphan · Account 1",
        canonicalProviderId: "orphan",
      }),
    ],
  );

  it("orders popular services first, then by name", () => {
    expect(merged.map((row) => row.id)).toEqual([
      "openai",
      "github-copilot",
      "anthropic",
      "orphan",
    ]);
  });

  it("attaches credential, env and custom accounts; first credential is active", () => {
    const openai = merged.find((row) => row.id === "openai")!;
    expect(openai.connected).toBe(true);
    expect(openai.accounts.map((account) => [account.kind, account.label, account.active])).toEqual([
      ["credential", "Account 1", true],
      ["credential", "Work", false],
      ["env", "OPENAI_API_KEY", true],
    ]);
    const anthropic = merged.find((row) => row.id === "anthropic")!;
    expect(anthropic.accounts).toHaveLength(1);
    expect(anthropic.accounts[0].kind).toBe("custom");
    expect(anthropic.accounts[0].provider?.providerId).toBe("anthropic-account-1");
    // Integration-only service still lists, unconnected, without models.
    const copilot = merged.find((row) => row.id === "github-copilot")!;
    expect(copilot.connected).toBe(false);
    expect(copilot.models).toEqual([]);
    // A saved account whose service vanished from both lists still shows.
    expect(merged.find((row) => row.id === "orphan")?.accounts).toHaveLength(1);
  });

  it("keeps standalone custom providers out of the service list", () => {
    expect(merged.some((row) => row.id === "my-gateway-account-1")).toBe(false);
    const standalone = standaloneCustomProviders([
      customAccountProvider(),
      customAccountProvider({ providerId: "gw", canonicalProviderId: undefined }),
    ]);
    expect(standalone.map((row) => row.providerId)).toEqual(["gw"]);
  });
});

describe("authBadges / providerInitials / searchProviders", () => {
  const merged = mergeProviders(
    parseProviderCatalog(catalogPayload),
    parseIntegrations(integrationsPayload),
    [],
  );

  it("derives badges from methods + env, catalog services always offer API key", () => {
    expect(authBadges(merged.find((row) => row.id === "openai")!)).toEqual([
      "OAuth",
      "API key",
      "Env",
    ]);
    // Catalog-only anthropic: env names + API-key account entry.
    expect(authBadges(merged.find((row) => row.id === "anthropic")!)).toEqual([
      "Env",
      "API key",
    ]);
    expect(authBadges(merged.find((row) => row.id === "github-copilot")!)).toEqual(["OAuth"]);
  });

  it("builds initials from names", () => {
    expect(providerInitials("GitHub Copilot")).toBe("GC");
    expect(providerInitials("OpenAI")).toBe("OA");
    expect(providerInitials("Anthropic")).toBe("AN");
    expect(providerInitials("xAI")).toBe("AI");
    expect(providerInitials("")).toBe("?");
  });

  it("searches by name, id and env var", () => {
    expect(searchProviders(merged, "claude")).toEqual([]);
    expect(searchProviders(merged, "anthropic").map((row) => row.id)).toEqual(["anthropic"]);
    expect(searchProviders(merged, "OPENAI_API").map((row) => row.id)).toEqual(["openai"]);
    expect(searchProviders(merged, "  ")).toHaveLength(merged.length);
  });
});

describe("account labels and provider ids", () => {
  it("picks the smallest unused Account N", () => {
    expect(nextAccountLabel([])).toBe("Account 1");
    expect(nextAccountLabel(["Account 1", "Work"])).toBe("Account 2");
    expect(nextAccountLabel(["account 1", "Account 3"])).toBe("Account 2");
    expect(nextAccountLabel(["Account 1", "Account 2"])).toBe("Account 3");
  });

  it("builds unique account provider ids", () => {
    expect(accountProviderId("openai", "Account 1", [])).toBe("openai-account-1");
    expect(accountProviderId("openai", "Account 1", ["openai-account-1"])).toBe(
      "openai-account-1-2",
    );
    expect(accountProviderId("github-copilot", "Work laptop", [])).toBe(
      "github-copilot-work-laptop",
    );
    expect(customAccountProviderId("My Gateway!", "Account 2", [])).toBe(
      "my-gateway-account-2",
    );
    expect(customAccountProviderId("My Gateway", "Account 1", ["my-gateway-account-1"])).toBe(
      "my-gateway-account-1-2",
    );
  });

  it("auto-generates a custom provider id from the name alone", () => {
    expect(customProviderId("Inferway", [])).toBe("inferway");
    expect(customProviderId("Inferway", ["inferway"])).toBe("inferway-2");
    expect(customProviderId("My Gateway!", ["my-gateway", "my-gateway-2"])).toBe(
      "my-gateway-3",
    );
  });

  it("saves a custom provider under its name only, no account label", () => {
    const payload = buildAccountSavePayload({
      customProviderName: "Inferway",
      providerId: customProviderId("Inferway", []),
      accountLabel: "",
      baseUrl: "https://api.inferway.example/v1",
      apiKey: "sk-test",
      models: [
        {
          modelId: "m1",
          name: "M1",
          tools: false,
          imageInput: false,
          imageOutput: false,
          disabled: false,
        },
      ],
    });
    expect(payload.providerId).toBe("inferway");
    expect(payload.providerName).toBe("Inferway");
    expect(payload.accountLabel).toBeUndefined();
    expect(payload.canonicalProviderId).toBeUndefined();
  });

  it("lists account labels for the next-label computation", () => {
    const merged = mergeProviders([], parseIntegrations(integrationsPayload), []);
    expect(accountLabels(merged[0].accounts)).toEqual([
      "Account 1",
      "Work",
      "OPENAI_API_KEY",
    ]);
  });
});

describe("model selection helpers", () => {
  const models: CatalogModel[] = [
    { modelId: "a", name: "Alpha", tools: true, imageInput: false, imageOutput: false, disabled: false },
    { modelId: "b", name: "Beta", tools: false, imageInput: true, imageOutput: false, disabled: true },
    { modelId: "c", name: "Gamma", tools: true, imageInput: false, imageOutput: true, disabled: false },
  ];

  it("defaults to enabled models; select-all includes disabled", () => {
    expect([...defaultSelectedModelIds(models)]).toEqual(["a", "c"]);
    expect([...selectAllModelIds(models)]).toEqual(["a", "b", "c"]);
    expect([...toggleModelId(new Set(["a"]), "b")]).toEqual(["a", "b"]);
    expect([...toggleModelId(new Set(["a", "b"]), "a")]).toEqual(["b"]);
    expect(selectedModels(models, new Set(["c"])).map((model) => model.modelId)).toEqual(["c"]);
  });

  it("searches models by name or id", () => {
    expect(searchModels(models, "alp").map((model) => model.modelId)).toEqual(["a"]);
    expect(searchModels(models, "B").map((model) => model.modelId)).toEqual(["b"]);
    expect(searchModels(models, "")).toHaveLength(3);
  });

  it("merges discovered models after catalog ones, keeping catalog metadata", () => {
    const merged = mergeDiscoveredModels(models, [
      { modelId: "a", name: "Endpoint Alpha" },
      { modelId: "d", name: "Delta" },
      { modelId: "d" },
      { modelId: "" },
    ]);
    expect(merged.map((model) => model.modelId)).toEqual(["a", "b", "c", "d"]);
    expect(merged[0].name).toBe("Alpha");
    expect(merged[3]).toEqual({
      modelId: "d",
      name: "Delta",
      tools: true,
      imageInput: false,
      imageOutput: false,
      disabled: false,
    });
  });
});

describe("payload builders", () => {
  const model: CatalogModel = {
    modelId: "gpt-x",
    name: "GPT X",
    context: 128000,
    tools: true,
    imageInput: true,
    imageOutput: false,
    disabled: false,
  };

  it("builds a catalog account batch save inheriting base URL and package", () => {
    const payload = buildAccountSavePayload({
      catalogProvider: {
        providerId: "openai",
        name: "OpenAI",
        baseUrl: "https://api.openai.com/v1",
        package: "@ai-sdk/openai",
      },
      providerId: "openai-account-2",
      accountLabel: "Account 2",
      baseUrl: "https://api.openai.com/v1",
      apiKey: "  sk-typed  ",
      models: [model],
    });
    expect(payload).toEqual({
      providerId: "openai-account-2",
      providerName: "OpenAI · Account 2",
      baseUrl: "",
      apiKey: "sk-typed",
      canonicalProviderId: "openai",
      accountLabel: "Account 2",
      models: [
        {
          modelId: "gpt-x",
          name: "GPT X",
          context: 128000,
          tools: true,
          imageInput: true,
          imageOutput: false,
          disabled: false,
        },
      ],
      replaceModels: true,
    });
    expect(payload).not.toHaveProperty("package");
  });

  it("sends a base-URL override for catalog accounts", () => {
    const payload = buildAccountSavePayload({
      catalogProvider: { providerId: "openai", name: "OpenAI", baseUrl: "https://api.openai.com/v1" },
      providerId: "openai-account-1",
      accountLabel: "Account 1",
      baseUrl: "https://proxy.example.com/v1",
      apiKey: "sk-typed",
      models: [],
    });
    expect(payload.baseUrl).toBe("https://proxy.example.com/v1");
  });

  it("builds a standalone custom account save without canonical id", () => {
    const payload = buildAccountSavePayload({
      customProviderName: "My Gateway",
      providerId: "my-gateway-account-1",
      accountLabel: "Account 1",
      baseUrl: "http://127.0.0.1:11434/v1",
      models: [model],
    });
    expect(payload.providerName).toBe("My Gateway · Account 1");
    expect(payload.baseUrl).toBe("http://127.0.0.1:11434/v1");
    expect(payload).not.toHaveProperty("canonicalProviderId");
    expect(payload).not.toHaveProperty("apiKey");
  });

  it("renames a custom account keeping id, models and saved key", () => {
    const payload = buildRenameCustomAccountPayload(customAccountProvider(), "Work");
    expect(payload.providerId).toBe("anthropic-account-1");
    expect(payload.providerName).toBe("Anthropic · Work");
    expect(payload.accountLabel).toBe("Work");
    expect(payload.canonicalProviderId).toBe("anthropic");
    expect(payload.baseUrl).toBe("");
    expect(payload.models.map((entry) => entry.modelId)).toEqual(["claude-sonnet"]);
    expect(payload).not.toHaveProperty("apiKey");
    // Explicit catalog name wins over suffix stripping.
    expect(
      buildRenameCustomAccountPayload(customAccountProvider(), "Work", "Claude").providerName,
    ).toBe("Claude · Work");
  });

  it("pins selected models first in provider/model key format", () => {
    expect(pinModelKeys(["openai/old", "anthropic/claude"], "openai", ["gpt-x", "old"])).toEqual([
      "openai/gpt-x",
      "openai/old",
      "anthropic/claude",
    ]);
  });
});

describe("OAuth attempt parsing", () => {
  it("parses attempt and status shapes", () => {
    expect(
      parseOAuthAttempt({
        attemptID: "att-1",
        url: "https://example.com/device",
        instructions: "Enter the code",
        mode: "code",
        paste: true,
      }),
    ).toEqual({
      attemptID: "att-1",
      url: "https://example.com/device",
      instructions: "Enter the code",
      mode: "code",
      paste: true,
    });
    expect(parseOAuthAttempt({ attemptID: "att-2", mode: "auto" }).mode).toBe("auto");
    expect(parseOAuthAttemptStatus({ status: "failed", message: "denied" })).toEqual({
      status: "failed",
      message: "denied",
    });
    expect(parseOAuthAttemptStatus(null).status).toBe("pending");
  });
});
