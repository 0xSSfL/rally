import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createPrefsStore,
  DEFAULT_PREFS,
  getNotificationPrivacy,
  getSubmitMode,
  NOTIFICATION_PRIVACY_STORAGE_KEY,
  parsePrefs,
  PREFS_CHANGED_EVENT,
  PREFS_STORAGE_KEY,
  readNotificationPrivacy,
  readSubmitMode,
  resetPrefs,
  setNotificationPrivacy,
  setPref,
  setSubmitMode,
  SUBMIT_MODE_STORAGE_KEY,
  writeNotificationPrivacy,
  writeSubmitMode,
  type PrefsStorage,
} from "./prefs";

function memoryStorage(initial: Record<string, string> = {}): PrefsStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
    removeItem: (key) => void data.delete(key),
  };
}

describe("parsePrefs", () => {
  it("returns defaults for missing or non-object input", () => {
    expect(parsePrefs(null)).toEqual(DEFAULT_PREFS);
    expect(parsePrefs(undefined)).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("dark")).toEqual(DEFAULT_PREFS);
    expect(parsePrefs(42)).toEqual(DEFAULT_PREFS);
  });

  it("keeps valid values and drops unknown keys", () => {
    const parsed = parsePrefs({
      reduceMotion: true,
      threadSort: "name",
      defaultModel: "some-model",
      notARealPref: true,
    });
    expect(parsed.reduceMotion).toBe(true);
    expect(parsed.threadSort).toBe("name");
    expect(parsed.defaultModel).toBe("some-model");
    // Legacy blob without the provider half of the pair: "" (the composer
    // resolves it only when unambiguous).
    expect(parsed.defaultModelProvider).toBe("");
    expect(
      parsePrefs({ defaultModel: "m", defaultModelProvider: "ollama" })
        .defaultModelProvider,
    ).toBe("ollama");
    expect(parsed).not.toHaveProperty("notARealPref");
    // Untouched fields keep their defaults.
    expect(parsed.notifications).toBe(DEFAULT_PREFS.notifications);
  });

  it("parses sound prefs, clamping volume into 0–1", () => {
    const parsed = parsePrefs({
      sounds: false,
      soundDone: false,
      soundError: true,
      soundApproval: "yes",
      soundVolume: 1.7,
    });
    expect(parsed.sounds).toBe(false);
    expect(parsed.soundDone).toBe(false);
    expect(parsed.soundError).toBe(true);
    expect(parsed.soundApproval).toBe(DEFAULT_PREFS.soundApproval);
    expect(parsed.soundMessage).toBe(DEFAULT_PREFS.soundMessage);
    expect(parsed.soundVolume).toBe(1);
    expect(parsePrefs({ soundVolume: -0.5 }).soundVolume).toBe(0);
    expect(parsePrefs({ soundVolume: 0.25 }).soundVolume).toBe(0.25);
    expect(parsePrefs({ soundVolume: "loud" }).soundVolume).toBe(
      DEFAULT_PREFS.soundVolume,
    );
    expect(parsePrefs({ soundVolume: Number.NaN }).soundVolume).toBe(
      DEFAULT_PREFS.soundVolume,
    );
    // Older stored blobs without sound fields get the defaults.
    expect(parsePrefs({ notifications: false }).sounds).toBe(true);
    expect(parsePrefs({}).soundVolume).toBe(0.5);
    // soundWhen: valid values round-trip, anything else is background.
    expect(DEFAULT_PREFS.soundWhen).toBe("background");
    expect(parsePrefs({ soundWhen: "never" }).soundWhen).toBe("never");
    expect(parsePrefs({ soundWhen: "always" }).soundWhen).toBe("always");
    expect(parsePrefs({ soundWhen: "sometimes" }).soundWhen).toBe("background");
    expect(parsePrefs({}).soundWhen).toBe("background");
  });

  it("falls back per-field on wrong types instead of failing whole", () => {
    const parsed = parsePrefs({
      notifications: "yes",
      threadSort: "sideways",
      defaultModel: 7,
      showSidebar: false,
    });
    expect(parsed.notifications).toBe(DEFAULT_PREFS.notifications);
    expect(parsed.threadSort).toBe(DEFAULT_PREFS.threadSort);
    expect(parsed.defaultModel).toBe(DEFAULT_PREFS.defaultModel);
    expect(parsed.showSidebar).toBe(false);
  });
});

describe("createPrefsStore", () => {
  it("loads persisted prefs and persists changes", () => {
    const storage = memoryStorage({
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: false }),
    });
    const store = createPrefsStore(storage);
    expect(store.get().sendWithEnter).toBe(false);

    store.set("showReasoning", false);
    const saved = JSON.parse(storage.data.get(PREFS_STORAGE_KEY) ?? "{}") as Record<
      string,
      unknown
    >;
    expect(saved.sendWithEnter).toBe(false);
    expect(saved.showReasoning).toBe(false);
  });

  it("survives corrupt stored JSON", () => {
    const storage = memoryStorage({ [PREFS_STORAGE_KEY]: "{not json" });
    expect(createPrefsStore(storage).get()).toEqual(DEFAULT_PREFS);
  });

  it("works without storage (hardened webview)", () => {
    const store = createPrefsStore(null);
    store.set("reduceMotion", true);
    expect(store.get().reduceMotion).toBe(true);
  });

  it("notifies subscribers and onChange only on effective change", () => {
    const onChange = vi.fn();
    const store = createPrefsStore(memoryStorage(), onChange);
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);

    store.set("notifications", DEFAULT_PREFS.notifications); // no-op
    expect(listener).not.toHaveBeenCalled();
    expect(onChange).not.toHaveBeenCalled();

    store.set("notifications", false);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ notifications: false }),
    );

    unsubscribe();
    store.set("notifications", true);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("update merges a patch and reset restores defaults", () => {
    const store = createPrefsStore(memoryStorage());
    store.update({ followSystemTheme: true, threadSort: "status" });
    expect(store.get().followSystemTheme).toBe(true);
    expect(store.get().threadSort).toBe("status");
    expect(store.reset()).toEqual(DEFAULT_PREFS);
  });
});

describe("submit mode", () => {
  it("defaults to enter with nothing stored, without writing a key", () => {
    const storage = memoryStorage();
    expect(readSubmitMode(storage)).toBe("enter");
    expect(storage.data.has(SUBMIT_MODE_STORAGE_KEY)).toBe(false);
    expect(readSubmitMode(null)).toBe("enter");
  });

  it("migrates legacy sendWithEnter and persists the migrated value", () => {
    const off = memoryStorage({
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: false }),
    });
    expect(readSubmitMode(off)).toBe("mod-enter");
    expect(off.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("mod-enter");

    const on = memoryStorage({
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: true }),
    });
    expect(readSubmitMode(on)).toBe("enter");
    expect(on.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("enter");
  });

  it("explicit key wins over the legacy blob; invalid values fall back", () => {
    const explicit = memoryStorage({
      [SUBMIT_MODE_STORAGE_KEY]: "mod-enter",
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: true }),
    });
    expect(readSubmitMode(explicit)).toBe("mod-enter");

    const invalid = memoryStorage({
      [SUBMIT_MODE_STORAGE_KEY]: "ctrl-enter",
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: false }),
    });
    expect(readSubmitMode(invalid)).toBe("mod-enter");

    const corrupt = memoryStorage({ [PREFS_STORAGE_KEY]: "{not json" });
    expect(readSubmitMode(corrupt)).toBe("enter");
  });

  it("writeSubmitMode persists under rally.submitMode", () => {
    const storage = memoryStorage();
    writeSubmitMode(storage, "mod-enter");
    expect(storage.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("mod-enter");
    expect(readSubmitMode(storage)).toBe("mod-enter");
  });
});

describe("notification privacy", () => {
  it("defaults to showing previews; only \"1\" hides them", () => {
    expect(readNotificationPrivacy(memoryStorage())).toBe(false);
    expect(readNotificationPrivacy(null)).toBe(false);
    expect(
      readNotificationPrivacy(
        memoryStorage({ [NOTIFICATION_PRIVACY_STORAGE_KEY]: "1" }),
      ),
    ).toBe(true);
    expect(
      readNotificationPrivacy(
        memoryStorage({ [NOTIFICATION_PRIVACY_STORAGE_KEY]: "yes" }),
      ),
    ).toBe(false);
  });

  it("writeNotificationPrivacy persists \"1\" / \"0\"", () => {
    const storage = memoryStorage();
    writeNotificationPrivacy(storage, true);
    expect(storage.data.get(NOTIFICATION_PRIVACY_STORAGE_KEY)).toBe("1");
    writeNotificationPrivacy(storage, false);
    expect(storage.data.get(NOTIFICATION_PRIVACY_STORAGE_KEY)).toBe("0");
    expect(readNotificationPrivacy(storage)).toBe(false);
  });
});

/** Stub localStorage + window so the singleton contract functions run. */
function stubBrowser(initial: Record<string, string> = {}) {
  const storage = memoryStorage(initial);
  const dispatchEvent = vi.fn((_event: Event) => true);
  vi.stubGlobal("localStorage", storage);
  vi.stubGlobal("window", { dispatchEvent });
  const changedEvents = () =>
    dispatchEvent.mock.calls
      .map((call) => call[0] as CustomEvent<unknown>)
      .filter((event) => event.type === PREFS_CHANGED_EVENT);
  return { storage, changedEvents };
}

describe("submit mode / privacy contract", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("getSubmitMode migrates a legacy blob; setSubmitMode persists and notifies", () => {
    const { storage, changedEvents } = stubBrowser({
      [PREFS_STORAGE_KEY]: JSON.stringify({ sendWithEnter: false }),
    });
    expect(getSubmitMode()).toBe("mod-enter");

    setSubmitMode("enter");
    expect(storage.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("enter");
    expect(getSubmitMode()).toBe("enter");
    const events = changedEvents();
    expect(events).toHaveLength(1);
    expect(events[0]?.detail).toEqual({
      submitMode: "enter",
      notificationPrivacy: false,
    });
  });

  it("setNotificationPrivacy persists \"1\" and notifies live", () => {
    const { storage, changedEvents } = stubBrowser();
    expect(getNotificationPrivacy()).toBe(false);

    setNotificationPrivacy(true);
    expect(storage.data.get(NOTIFICATION_PRIVACY_STORAGE_KEY)).toBe("1");
    expect(getNotificationPrivacy()).toBe(true);
    expect(changedEvents()).toHaveLength(1);
    expect(changedEvents()[0]?.detail).toEqual({
      submitMode: "enter",
      notificationPrivacy: true,
    });
  });

  it("a legacy setPref(\"sendWithEnter\") write syncs the submit mode", () => {
    const { storage, changedEvents } = stubBrowser();
    setPref("sendWithEnter", false);
    expect(storage.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("mod-enter");
    expect(getSubmitMode()).toBe("mod-enter");
    expect(changedEvents().length).toBeGreaterThan(0);

    setPref("sendWithEnter", true);
    expect(storage.data.get(SUBMIT_MODE_STORAGE_KEY)).toBe("enter");
  });

  it("resetPrefs restores submit mode and privacy defaults", () => {
    const { changedEvents } = stubBrowser({
      [SUBMIT_MODE_STORAGE_KEY]: "mod-enter",
      [NOTIFICATION_PRIVACY_STORAGE_KEY]: "1",
    });
    expect(getSubmitMode()).toBe("mod-enter");
    expect(getNotificationPrivacy()).toBe(true);

    resetPrefs();
    expect(getSubmitMode()).toBe("enter");
    expect(getNotificationPrivacy()).toBe(false);
    expect(changedEvents().length).toBeGreaterThan(0);
  });
});
