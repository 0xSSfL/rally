/**
 * Copy text to the system clipboard, with fallbacks.
 *
 * `navigator.clipboard` is missing or denied in some webviews (WebKitGTK in
 * particular), where the copy click otherwise fails silently. The order is:
 * the async clipboard API, the legacy selection + `execCommand("copy")`, and
 * finally the desktop shell's own GTK clipboard.
 */
import { invoke } from "@tauri-apps/api/core";

export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Denied or unavailable: try the legacy path.
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.left = "-10000px";
    area.style.top = "0";
    document.body.appendChild(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    if (copied) return true;
  } catch {
    // Fall through to the native clipboard.
  }
  try {
    await invoke("copy_text", { text });
    return true;
  } catch {
    return false;
  }
}

/** Image types providers accept, in preference order. */
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/**
 * Read an image file from the system clipboard, or null when there is
 * none. WebKitGTK delivers screenshot pastes with an empty
 * `clipboardData` and unreliable `navigator.clipboard.read()`, so the
 * desktop shell's GTK clipboard is tried first; the async clipboard API
 * covers browser preview and other webviews.
 */
export async function readClipboardImageFile(): Promise<File | null> {
  try {
    const dataUrl = await invoke<string | null>("read_clipboard_image");
    // A null from the desktop shell is authoritative (no image, or over
    // the size cap): do not fall through to the web API, which on
    // WebKitGTK is the unreliable path this command exists to avoid and
    // elsewhere can raise a clipboard-read permission prompt on an
    // ordinary empty paste.
    if (!dataUrl) return null;
    const blob = await (await fetch(dataUrl)).blob();
    return new File([blob], "", { type: blob.type || "image/png" });
  } catch {
    // Not the desktop shell (browser preview): try the web API.
  }
  try {
    for (const item of await navigator.clipboard.read()) {
      const type = IMAGE_TYPES.find((entry) => item.types.includes(entry));
      if (!type) continue;
      const blob = await item.getType(type);
      return new File([blob], "", { type: blob.type || type });
    }
  } catch {
    // Denied or unavailable.
  }
  return null;
}
