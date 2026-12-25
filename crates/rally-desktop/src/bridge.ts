/**
 * The only module that talks to Tauri IPC. Everything else in the frontend is
 * plain web code, so the whole UI also runs in a browser ("preview" mode).
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** True when Vite is serving the UI outside of a Tauri webview. */
export const preview = !("__TAURI_INTERNALS__" in window);

/** Address used by `rally serve` when there is no Tauri backend to ask. */
export const PREVIEW_SERVER_URL = "http://127.0.0.1:4096";

/** All Tauri commands go through here. */
export async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (preview) {
    throw new Error(`Tauri command "${command}" is unavailable in browser preview`);
  }
  return invoke<T>(command, args);
}

/** All Tauri event listeners go through here; returns an unlisten function. */
export async function subscribe<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<() => void> {
  if (preview) return () => {};
  try {
    return await listen<T>(event, (incoming) => handler(incoming.payload));
  } catch {
    return () => {};
  }
}

import type { WalTheme } from "./theme";

/** Read the user's live pywal palette + font from the Tauri backend. */
export async function getWalTheme(): Promise<WalTheme | null> {
  if (preview) return null;
  try {
    return await call<WalTheme>("wal_theme");
  } catch {
    return null;
  }
}

/**
 * `server_url` returns the axum server's base URL (no `/api` suffix).
 * Falls back to the local dev address when running in a plain browser.
 */
export async function getServerUrl(): Promise<string> {
  if (!preview) {
    try {
      const url = await call<string>("server_url");
      if (typeof url === "string" && url.trim().length > 0) {
        return url.trim().replace(/\/+$/, "");
      }
    } catch {
      // Backend not ready / command unavailable: use the preview address.
    }
  }
  return PREVIEW_SERVER_URL;
}
