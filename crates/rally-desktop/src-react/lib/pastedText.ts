/**
 * Large plain-text pastes in the composer.
 *
 * A paste larger than this (bytes or lines) attaches as a text file
 * instead of landing in the composer textarea, where tens of thousands
 * of characters make typing and rendering crawl. The agent still
 * receives the full text, as a file part (see lib/attachments.ts).
 */
export const PASTE_ATTACHMENT_BYTES = 16 * 1024;
export const PASTE_ATTACHMENT_LINES = 200;

/** Whether a plain-text paste is large enough to attach as a file. */
export function shouldAttachPastedText(text: string): boolean {
  if (text.length > PASTE_ATTACHMENT_BYTES) return true;
  // Byte length can exceed char length for non-ASCII; only measure when
  // it could cross the threshold, so small pastes stay free.
  if (
    text.length > PASTE_ATTACHMENT_BYTES / 4 &&
    new TextEncoder().encode(text).length > PASTE_ATTACHMENT_BYTES
  ) {
    return true;
  }
  let lines = 1;
  for (let i = 0; i < text.length - 1; i++) {
    if (text.charCodeAt(i) === 10 && ++lines > PASTE_ATTACHMENT_LINES) {
      return true;
    }
  }
  return false;
}
