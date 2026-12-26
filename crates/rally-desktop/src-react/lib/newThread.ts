/**
 * New thread is not a form. Every entry point (sidebar, project +, search)
 * asks for a fresh blank composer in the active project; the home route
 * owns that composer and resets it on this request. The nonce also rides
 * in sessionStorage so a request made on another route still produces a
 * blank composer after navigation, instead of reviving the home draft.
 */
export const NEW_THREAD_EVENT = "rally:new-thread";
const NONCE_KEY = "rally.new-thread-nonce";

export function requestNewThread(): string {
  const nonce = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  try {
    window.sessionStorage.setItem(NONCE_KEY, nonce);
  } catch {
    // The event below still resets an already-mounted home composer.
  }
  window.dispatchEvent(new CustomEvent<string>(NEW_THREAD_EVENT, { detail: nonce }));
  return nonce;
}

export function storedNewThreadNonce(): string {
  try {
    return window.sessionStorage.getItem(NONCE_KEY) ?? "home";
  } catch {
    return "home";
  }
}
