import { describe, expect, it } from "vitest";

import {
  FACTORY_LOCAL_STORAGE_KEY,
  loadLocalFactory,
  saveLocalFactory,
  type FactoryStorage,
} from "./factoryLocal";

function fakeStorage(): FactoryStorage & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
  };
}

const ticket = {
  id: "local-1",
  title: "Local ticket",
  outcome: "It works locally",
  constraints: [],
  verify: { command: "npm test" },
  budget: { maxMinutes: 60, maxAttempts: 3, maxDiffLines: 400 },
};

describe("local factory persistence", () => {
  it("round-trips dispatcher state and ledger through storage", () => {
    const storage = fakeStorage();
    const { dispatcher } = loadLocalFactory(storage);
    expect(dispatcher.dispatch(ticket).ok).toBe(true);
    dispatcher.park("local-1", "waiting on owner");
    expect(saveLocalFactory(dispatcher, storage)).toBe(true);
    expect(storage.map.has(FACTORY_LOCAL_STORAGE_KEY)).toBe(true);

    const reloaded = loadLocalFactory(storage);
    expect(reloaded.loadError).toBeUndefined();
    expect(reloaded.dispatcher.record("local-1")?.state).toBe("parked");
    expect(reloaded.dispatcher.record("local-1")?.statusNote).toBe(
      "waiting on owner",
    );
    expect(reloaded.dispatcher.ledger.all().map((e) => e.event)).toEqual([
      "planned",
      "dispatched",
      "parked",
    ]);
  });

  it("corrupt saved data starts empty but says so", () => {
    const storage = fakeStorage();
    storage.map.set(FACTORY_LOCAL_STORAGE_KEY, "{not json");
    const { dispatcher, loadError } = loadLocalFactory(storage);
    expect(dispatcher.recordsSnapshot()).toEqual([]);
    expect(loadError).toContain("corrupt");
  });

  it("missing storage is a fresh in-memory factory; save reports refusal", () => {
    const { dispatcher, loadError } = loadLocalFactory(null);
    expect(loadError).toBeUndefined();
    expect(saveLocalFactory(dispatcher, null)).toBe(false);
    const refusing: FactoryStorage = {
      getItem: () => null,
      setItem: () => {
        throw new Error("quota");
      },
    };
    expect(saveLocalFactory(dispatcher, refusing)).toBe(false);
  });
});
