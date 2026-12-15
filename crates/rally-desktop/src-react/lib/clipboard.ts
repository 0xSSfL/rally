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
