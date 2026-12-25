import { describe, expect, it } from "vitest";

import {
  applyNewProvider,
  applyProviderSelection,
  buildSavePayload,
  buildTestPayload,
  formForEdit,
  formForNewModel,
  parseCustomModelTestResult,
  parseCustomProviders,
  validateCustomModelForm,
  type CustomModelForm,
  type CustomProvider,
} from "./customModels";

const savedProvider: CustomProvider = {
  providerId: "my-gateway",
  providerName: "My Gateway",
  baseUrl: "https://api.example.com/v1",
  hasApiKey: true,
  models: [
    {
      modelId: "vendor/model-a",
      name: "Model A",
      context: 128000,
      output: 8192,
      tools: true,
      imageInput: true,
      imageOutput: false,
      disabled: false,
    },
  ],
};

function validNewForm(patch: Partial<CustomModelForm> = {}): CustomModelForm {
  return {
    ...formForNewModel([], { forceNewProvider: true }),
    providerId: "local",
    providerName: "Local runtime",
    baseUrl: "http://127.0.0.1:11434/v1",
    modelId: "llama3.1:8b",
    ...patch,
  };
}

describe("parseCustomProviders", () => {
  it("parses the contract shape and defaults missing fields", () => {
    const rows = parseCustomProviders({
      providers: [
        {
          providerId: "gw",
          providerName: "Gateway",
          baseUrl: "https://api.example.com/v1",
          hasApiKey: true,
          models: [{ modelId: "m1", name: "M1", context: 1000, tools: true }],
        },
        { providerName: "no id — dropped", models: [] },
        "garbage",
      ],
    });
    expect(rows).toHaveLength(1);
    expect(rows[0].hasApiKey).toBe(true);
    expect(rows[0].models[0]).toEqual({
      modelId: "m1",
      name: "M1",
      context: 1000,
      output: undefined,
      tools: true,
      imageInput: false,
      imageOutput: false,
      disabled: false,
    });
  });

  it("never surfaces a key even if a server mistakenly sends one", () => {
    const rows = parseCustomProviders({
      providers: [
        {
          providerId: "gw",
          providerName: "Gateway",
          baseUrl: "https://api.example.com/v1",
          hasApiKey: true,
          apiKey: "sk-should-never-appear",
          models: [],
        },
      ],
    });
    expect(JSON.stringify(rows)).not.toContain("sk-should-never-appear");
    expect(rows[0]).not.toHaveProperty("apiKey");
  });

  it("returns [] for an empty or malformed payload", () => {
    expect(parseCustomProviders(null)).toEqual([]);
    expect(parseCustomProviders({})).toEqual([]);
    expect(parseCustomProviders({ providers: "nope" })).toEqual([]);
  });
});

describe("form initialisation — the saved key is never shown", () => {
  it("edit form starts with an empty key field and hasSavedApiKey set", () => {
    const form = formForEdit(savedProvider, savedProvider.models[0]);
    expect(form.apiKey).toBe("");
    expect(form.hasSavedApiKey).toBe(true);
    expect(form.clearApiKey).toBe(false);
    expect(form.originalModelId).toBe("vendor/model-a");
    expect(form.enabled).toBe(true);
  });

  it("new-model form preselects a saved provider without its key", () => {
    const form = formForNewModel([savedProvider]);
    expect(form.providerMode).toBe("existing");
    expect(form.providerId).toBe("my-gateway");
    expect(form.baseUrl).toBe(savedProvider.baseUrl);
    expect(form.apiKey).toBe("");
    expect(form.hasSavedApiKey).toBe(true);
  });

  it("forceNewProvider starts blank even when providers exist", () => {
    const form = formForNewModel([savedProvider], { forceNewProvider: true });
    expect(form.providerMode).toBe("new");
    expect(form.providerId).toBe("");
    expect(form.hasSavedApiKey).toBe(false);
  });

  it("switching provider drops a typed key", () => {
    const typed = { ...validNewForm(), apiKey: "sk-typed" };
    expect(applyProviderSelection(typed, savedProvider).apiKey).toBe("");
    expect(applyNewProvider(typed).apiKey).toBe("");
  });
});

describe("validateCustomModelForm", () => {
  it("accepts a valid new provider + model", () => {
    expect(validateCustomModelForm(validNewForm())).toEqual({});
  });

  it("requires provider id/name, base URL and model id", () => {
    const errors = validateCustomModelForm(formForNewModel([], { forceNewProvider: true }));
    expect(errors.providerId).toBeTruthy();
    expect(errors.providerName).toBeTruthy();
    expect(errors.baseUrl).toBeTruthy();
    expect(errors.modelId).toBeTruthy();
  });

  it("rejects provider ids with spaces or slashes and non-http URLs", () => {
    const errors = validateCustomModelForm(
      validNewForm({ providerId: "my gateway/x", baseUrl: "api.example.com" }),
    );
    expect(errors.providerId).toBeTruthy();
    expect(errors.baseUrl).toBeTruthy();
    expect(
      validateCustomModelForm(validNewForm({ baseUrl: "ftp://example.com" })).baseUrl,
    ).toBeTruthy();
  });

  it("rejects re-creating an existing provider id as new", () => {
    const errors = validateCustomModelForm(
      validNewForm({ providerId: "my-gateway" }),
      [savedProvider],
    );
    expect(errors.providerId).toContain("already exists");
  });

  it("rejects a duplicate model id on the same provider when adding", () => {
    const form = {
      ...formForNewModel([savedProvider]),
      modelId: "vendor/model-a",
    };
    expect(validateCustomModelForm(form, [savedProvider]).modelId).toContain("already exists");
    // Editing that same model is fine.
    const edit = formForEdit(savedProvider, savedProvider.models[0]);
    expect(validateCustomModelForm(edit, [savedProvider]).modelId).toBeUndefined();
  });

  it("rejects model ids with spaces", () => {
    expect(validateCustomModelForm(validNewForm({ modelId: "my model" })).modelId).toBeTruthy();
  });

  it("validates token limits: whole numbers, output within context", () => {
    expect(validateCustomModelForm(validNewForm({ context: "12.5" })).context).toBeTruthy();
    expect(validateCustomModelForm(validNewForm({ context: "-1" })).context).toBeTruthy();
    expect(validateCustomModelForm(validNewForm({ output: "0" })).output).toBeTruthy();
    expect(
      validateCustomModelForm(validNewForm({ context: "1000", output: "2000" })).output,
    ).toContain("larger than the context");
    expect(
      validateCustomModelForm(validNewForm({ context: "128000", output: "8192" })),
    ).toEqual({});
  });

  it("rejects clearing and replacing the key at the same time", () => {
    const form = {
      ...formForEdit(savedProvider, savedProvider.models[0]),
      apiKey: "sk-new",
      clearApiKey: true,
    };
    expect(validateCustomModelForm(form).apiKey).toBeTruthy();
  });
});

describe("buildSavePayload", () => {
  it("omits apiKey when blank so the saved key is kept", () => {
    const payload = buildSavePayload(formForEdit(savedProvider, savedProvider.models[0]));
    expect(payload).not.toHaveProperty("apiKey");
    expect(payload).not.toHaveProperty("clearApiKey");
    expect(payload).not.toHaveProperty("originalModelId");
    expect(payload.disabled).toBe(false);
    expect(payload.context).toBe(128000);
    expect(payload.output).toBe(8192);
  });

  it("sends a typed replacement key, trimmed", () => {
    const form = { ...formForEdit(savedProvider, savedProvider.models[0]), apiKey: "  sk-new  " };
    expect(buildSavePayload(form).apiKey).toBe("sk-new");
  });

  it("sends clearApiKey only when requested", () => {
    const form = { ...formForEdit(savedProvider, savedProvider.models[0]), clearApiKey: true };
    const payload = buildSavePayload(form);
    expect(payload.clearApiKey).toBe(true);
    expect(payload).not.toHaveProperty("apiKey");
  });

  it("sends originalModelId only on rename", () => {
    const renamed = {
      ...formForEdit(savedProvider, savedProvider.models[0]),
      modelId: "vendor/model-b",
    };
    expect(buildSavePayload(renamed).originalModelId).toBe("vendor/model-a");
    expect(buildSavePayload(renamed).modelId).toBe("vendor/model-b");
  });

  it("defaults the display name to the model id and maps enabled→disabled", () => {
    const payload = buildSavePayload(validNewForm({ name: "  ", enabled: false }));
    expect(payload.name).toBe("llama3.1:8b");
    expect(payload.disabled).toBe(true);
    expect(payload).not.toHaveProperty("context");
    expect(payload).not.toHaveProperty("output");
  });

  it("parses token limits to numbers", () => {
    const payload = buildSavePayload(validNewForm({ context: " 64000 ", output: "4096" }));
    expect(payload.context).toBe(64000);
    expect(payload.output).toBe(4096);
  });
});

describe("buildTestPayload", () => {
  it("reuses the saved key via providerId when the key field is blank", () => {
    const payload = buildTestPayload(formForEdit(savedProvider, savedProvider.models[0]));
    expect(payload).toEqual({
      providerId: "my-gateway",
      baseUrl: "https://api.example.com/v1",
      modelId: "vendor/model-a",
    });
    expect(payload).not.toHaveProperty("apiKey");
  });

  it("sends a typed key and no providerId for a new provider", () => {
    const payload = buildTestPayload(validNewForm({ apiKey: "sk-typed" }));
    expect(payload.apiKey).toBe("sk-typed");
    expect(payload).not.toHaveProperty("providerId");
  });

  it("tests keylessly when the saved key is being cleared", () => {
    const form = { ...formForEdit(savedProvider, savedProvider.models[0]), clearApiKey: true };
    const payload = buildTestPayload(form);
    expect(payload).not.toHaveProperty("providerId");
    expect(payload).not.toHaveProperty("apiKey");
  });

  it("omits modelId when blank", () => {
    expect(buildTestPayload(validNewForm({ modelId: "" }))).not.toHaveProperty("modelId");
  });
});

describe("account entries (canonicalProviderId / accountLabel)", () => {
  const accountProvider: CustomProvider = {
    providerId: "openai-account-1",
    providerName: "OpenAI · Account 1",
    baseUrl: "",
    canonicalProviderId: "openai",
    accountLabel: "Account 1",
    hasApiKey: true,
    models: [
      {
        modelId: "gpt-x",
        name: "GPT X",
        tools: true,
        imageInput: false,
        imageOutput: false,
        disabled: false,
      },
    ],
  };

  it("parses canonicalProviderId and accountLabel", () => {
    const rows = parseCustomProviders({ providers: [accountProvider] });
    expect(rows[0].canonicalProviderId).toBe("openai");
    expect(rows[0].accountLabel).toBe("Account 1");
    expect(rows[0].baseUrl).toBe("");
  });

  it("edit form allows an empty base URL when the catalog default is inherited", () => {
    const form = formForEdit(accountProvider, accountProvider.models[0]);
    expect(form.canonicalProviderId).toBe("openai");
    expect(validateCustomModelForm(form, [accountProvider]).baseUrl).toBeUndefined();
    // Without a canonical parent the base URL is still required.
    expect(
      validateCustomModelForm({ ...form, canonicalProviderId: undefined }).baseUrl,
    ).toBeTruthy();
  });

  it("save payload preserves canonicalProviderId and accountLabel", () => {
    const payload = buildSavePayload(formForEdit(accountProvider, accountProvider.models[0]));
    expect(payload.canonicalProviderId).toBe("openai");
    expect(payload.accountLabel).toBe("Account 1");
    expect(payload.baseUrl).toBe("");
    expect(payload).not.toHaveProperty("apiKey");
  });
});

describe("parseCustomModelTestResult", () => {
  it("parses discovered models and defaults the rest", () => {
    expect(
      parseCustomModelTestResult({
        ok: true,
        status: 200,
        message: "ok",
        modelFound: true,
        models: [{ modelId: "m1", name: "M1" }, { modelId: "m2" }, { name: "no id" }],
      }),
    ).toEqual({
      ok: true,
      status: 200,
      message: "ok",
      modelFound: true,
      models: [{ modelId: "m1", name: "M1" }, { modelId: "m2" }],
    });
    expect(parseCustomModelTestResult(null)).toEqual({ ok: false, status: 0, message: "" });
  });
});
