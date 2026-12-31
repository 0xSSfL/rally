/**
 * Local factory persistence: the board's real feed.
 *
 * A core Dispatcher (lib/factory.ts) is persisted as one JSON snapshot in
 * browser storage (localStorage in the desktop webview / browser profile).
 * This is explicitly local state: tickets created and dispatched here live
 * in this profile only, are labelled as such in the UI, and dispatching
 * records the dispatch plan + ledger locally — it does not spawn agents.
 * When a host feed exists, it replaces this module, not the board.
 */

import { Dispatcher } from "./factory";

export const FACTORY_LOCAL_STORAGE_KEY = "rally.factory.local.v1";

export interface FactoryStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface LoadedFactory {
  dispatcher: Dispatcher;
  /** Set when stored data was unreadable and a fresh dispatcher started. */
  loadError?: string;
}

function defaultStorage(): FactoryStorage | null {
  try {
    if (typeof window === "undefined") return null;
    return window.localStorage;
  } catch {
    return null;
  }
}

/**
 * Load the persisted dispatcher. Missing storage (SSR, privacy mode) or no
 * saved snapshot yields a fresh dispatcher; corrupt data also yields a
 * fresh one but with loadError set so the page can say so instead of
 * silently pretending the tickets never existed.
 */
export function loadLocalFactory(
  storage: FactoryStorage | null = defaultStorage(),
): LoadedFactory {
  if (!storage) return { dispatcher: new Dispatcher() };
  let raw: string | null;
  try {
    raw = storage.getItem(FACTORY_LOCAL_STORAGE_KEY);
  } catch (error) {
    return {
      dispatcher: new Dispatcher(),
      loadError: `local factory storage unreadable: ${String(error)}`,
    };
  }
  if (raw === null || raw.trim() === "") return { dispatcher: new Dispatcher() };
  try {
    return { dispatcher: Dispatcher.restore(JSON.parse(raw) as unknown) };
  } catch (error) {
    return {
      dispatcher: new Dispatcher(),
      loadError:
        `saved local factory data was corrupt and was not loaded ` +
        `(${error instanceof Error ? error.message : String(error)}). ` +
        `Starting empty; the corrupt value stays until the next save.`,
    };
  }
}

/** Persist the dispatcher snapshot. Returns false when storage refuses. */
export function saveLocalFactory(
  dispatcher: Dispatcher,
  storage: FactoryStorage | null = defaultStorage(),
): boolean {
  if (!storage) return false;
  try {
    storage.setItem(
      FACTORY_LOCAL_STORAGE_KEY,
      JSON.stringify(dispatcher.snapshot()),
    );
    return true;
  } catch {
    return false;
  }
}
