/**
 * Prompt history for the composer.
 *
 * Entries live in localStorage under `rally.prompt-history`, oldest first and
 * newest last, capped at {@link PROMPT_HISTORY_LIMIT}. Consecutive duplicates
 * collapse so re-sending the same prompt does not fill the list. Storage is
 * best-effort: a hardened webview may deny it and the composer still works.
 */

const HISTORY_KEY = "rally.prompt-history";

export const PROMPT_HISTORY_LIMIT = 50;

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** Read the stored history, ignoring anything malformed or stale. */
export function readPromptHistory(): string[] {
  const store = storage();
  if (!store) return [];
  try {
    const raw = store.getItem(HISTORY_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((entry): entry is string => typeof entry === "string" && entry.trim().length > 0)
      .slice(-PROMPT_HISTORY_LIMIT);
  } catch {
    return [];
  }
}

/** Append a sent prompt (deduping consecutive repeats) and return the result. */
export function pushPromptHistory(prompt: string): string[] {
  const value = prompt.trim();
  const history = readPromptHistory();
  if (value.length === 0) return history;
  if (history[history.length - 1] !== value) history.push(value);
  const capped = history.slice(-PROMPT_HISTORY_LIMIT);
  const store = storage();
  if (store) {
    try {
      store.setItem(HISTORY_KEY, JSON.stringify(capped));
    } catch {
      // Ignore quota / privacy-mode failures; in-memory recall still works.
    }
  }
  return capped;
}
