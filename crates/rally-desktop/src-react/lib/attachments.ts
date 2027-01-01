/**
 * Composer attachments: classification, validation and the wire shapes for
 * files a person attaches to a prompt (picker, drag-and-drop, paste) or
 * references from the project tree (`@` menu).
 *
 * The server materializes every attachment itself (see
 * crates/rally-core/src/attachment.rs): it sniffs the real bytes, drops
 * image types providers cannot take, and enforces the same 20 MiB cap.
 * The checks here exist so the composer can refuse a file immediately,
 * with a readable reason, instead of after a round trip.
 */
import { mediaUrl } from "./api";

export type AttachmentKind = "image" | "pdf" | "audio" | "text" | "unsupported";

export interface ComposerAttachment {
  id: string;
  name: string;
  mime: string;
  size: number;
  kind: AttachmentKind;
  /** Inline bytes as a data URL (picker / drop / paste). */
  dataUrl?: string;
  /** `file://` URI for a file already on the server's disk (`@` menu). */
  fileUri?: string;
  /** Placeholder written into the prompt text, e.g. `[Image 1]`. */
  token?: string;
}

/** Mirrors the server's `MAX_ATTACHMENT_BYTES`. */
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

/** Image types providers accept; the server drops every other image type. */
const IMAGE_MIMES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);

/** Image types the server drops, refused here even under a text-y name. */
const DROPPED_IMAGE_MIMES = new Set([
  "image/bmp",
  "image/x-ms-bmp",
  "image/heic",
  "image/heif",
  "image/avif",
  "image/svg+xml",
]);

const TEXT_EXTENSIONS = new Set([
  "md",
  "json",
  "ts",
  "tsx",
  "js",
  "rs",
  "py",
  "csv",
  "txt",
  "log",
  "yml",
  "yaml",
  "toml",
  "html",
  "css",
  "sh",
]);

/** Extension fallback for when the OS reports no MIME type at all. */
const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp"]);

/** Audio types the composer accepts; the server sniffs the real bytes. */
const AUDIO_MIMES = new Set([
  "audio/mpeg",
  "audio/mp3",
  "audio/wav",
  "audio/x-wav",
  "audio/wave",
  "audio/ogg",
  "audio/flac",
  "audio/x-flac",
  "audio/mp4",
  "audio/m4a",
  "audio/x-m4a",
  "audio/aac",
]);
const AUDIO_EXTENSIONS = new Set(["mp3", "wav", "ogg", "oga", "flac", "m4a", "aac", "opus"]);

function extensionOf(name: string): string {
  const base = name.split(/[\\/]/).pop() ?? "";
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(dot + 1).toLowerCase() : "";
}

/**
 * What the composer may do with a file. MIME wins when present; the
 * extension decides for text files (whose MIME is often missing or
 * `application/json`-style) and as a fallback when no MIME was reported.
 */
export function classifyAttachment(name: string, mime: string): AttachmentKind {
  const type = mime.split(";")[0].trim().toLowerCase();
  if (IMAGE_MIMES.has(type)) return "image";
  if (DROPPED_IMAGE_MIMES.has(type)) return "unsupported";
  if (type === "application/pdf") return "pdf";
  if (AUDIO_MIMES.has(type)) return "audio";
  if (type.startsWith("text/")) return "text";
  const extension = extensionOf(name);
  if (TEXT_EXTENSIONS.has(extension)) return "text";
  if ((type === "" || type === "application/octet-stream") && AUDIO_EXTENSIONS.has(extension)) {
    return "audio";
  }
  if (type === "") {
    if (IMAGE_EXTENSIONS.has(extension)) return "image";
    if (extension === "pdf") return "pdf";
    if (AUDIO_EXTENSIONS.has(extension)) return "audio";
  }
  return "unsupported";
}

/** Human-readable refusal for the composer, or null when attachable. */
export function validateAttachment(name: string, mime: string, size: number): string | null {
  if (classifyAttachment(name, mime) === "unsupported") {
    return `“${name}” is not a supported attachment. Attach a PNG, JPEG, GIF or WebP image, a PDF, an audio file (MP3, WAV, OGG, FLAC or M4A), or a text file.`;
  }
  if (size > MAX_ATTACHMENT_BYTES) {
    return `“${name}” is ${formatAttachmentSize(size)} — attachments are limited to ${formatAttachmentSize(MAX_ATTACHMENT_BYTES)}.`;
  }
  return null;
}

/**
 * Files carried by a paste/drop `DataTransfer`. Chromium fills `files`;
 * WebKitGTK (Tauri on Linux) can expose a clipboard image only through
 * `items` (`kind: "file"`, `getAsFile()`) with `files` empty, so reading
 * `files` alone silently drops screenshot pastes there. `items` is read
 * only when `files` is empty: when populated, `files` is already the
 * complete list, and Chromium's `getAsFile()` returns a fresh `File`
 * object per call, so merging both would attach every file twice.
 */
export function clipboardFiles(data: {
  files?: ArrayLike<File> | null;
  items?: ArrayLike<{ kind: string; getAsFile?: () => File | null }> | null;
}): File[] {
  const files = Array.from(data.files ?? []);
  if (files.length > 0) return files;
  for (const item of Array.from(data.items ?? [])) {
    if (item.kind !== "file") continue;
    const file = item.getAsFile?.();
    if (file) files.push(file);
  }
  return files;
}

/** True for an image file the composer cannot attach as-is (BMP/HEIC/…). */
export function isUnsupportedImageFile(file: { name: string; type: string }): boolean {
  return file.type.toLowerCase().startsWith("image/") && classifyAttachment(file.name, file.type) === "unsupported";
}

export interface UriListAttachment {
  name: string;
  mime: string;
  fileUri: string;
  kind: AttachmentKind;
}

const URI_MIME_BY_EXTENSION: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  pdf: "application/pdf",
  mp3: "audio/mpeg",
  wav: "audio/wav",
  ogg: "audio/ogg",
  flac: "audio/flac",
  m4a: "audio/mp4",
};

/**
 * Attachable `file://` entries from a `text/uri-list` clipboard payload
 * (copying a file in Nautilus/Dolphin/Finder). Only known image/PDF/audio
 * extensions qualify, so pasting a copied path as text stays text for
 * everything else. The server reads and sniffs the file itself.
 */
export function uriListAttachments(uriList: string): UriListAttachment[] {
  const out: UriListAttachment[] = [];
  for (const line of uriList.split(/\r?\n/)) {
    const uri = line.trim();
    if (!uri || uri.startsWith("#") || !uri.toLowerCase().startsWith("file://")) continue;
    let name = "";
    try {
      name = decodeURIComponent(uri.split(/[?#]/)[0].split("/").pop() ?? "");
    } catch {
      continue;
    }
    const mime = URI_MIME_BY_EXTENSION[extensionOf(name)];
    if (!name || !mime) continue;
    out.push({ name, mime, fileUri: uri, kind: classifyAttachment(name, mime) });
  }
  return out;
}

/**
 * Whether a paste with no usable files should try the native clipboard
 * image read: an advertised image type, an image `file://` URI, or a
 * completely empty clipboardData (WebKitGTK screenshot). Plain text
 * pastes never qualify.
 */
export function pasteNeedsNativeImage(types: string[], uriList: string): boolean {
  if (types.length === 0) return true;
  if (types.some((type) => type.toLowerCase().startsWith("image/"))) return true;
  return uriListAttachments(uriList).some((entry) => entry.kind === "image");
}

let fallbackIdCounter = 0;

function attachmentId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  fallbackIdCounter += 1;
  return `attachment-${Date.now().toString(36)}-${fallbackIdCounter}`;
}

/**
 * Read a picked/dropped/pasted file into a composer attachment (bytes
 * inline as a data URL). Callers validate first with
 * {@link validateAttachment} and supply a fallback name for clipboard
 * files, whose `name` may be empty.
 */
export function fileToAttachment(file: File, token?: string): Promise<ComposerAttachment> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () =>
      reject(reader.error ?? new Error(`Could not read “${file.name || "attachment"}”.`));
    reader.onload = () => {
      resolve({
        id: attachmentId(),
        name: file.name || "attachment",
        mime: file.type,
        size: file.size,
        kind: classifyAttachment(file.name, file.type),
        dataUrl: typeof reader.result === "string" ? reader.result : undefined,
        ...(token ? { token } : {}),
      });
    };
    reader.readAsDataURL(file);
  });
}

/** One file entry of a `POST /api/session/{id}/prompt` body. */
export interface PromptFileInput {
  uri: string;
  name?: string;
  mention?: { start: number; end: number; text: string };
}

/**
 * Wire shape for one attachment. When the attachment has a token and that
 * token still appears in the prompt text (at or after `searchFrom`, so
 * repeated sends of identical tokens resolve left to right), the mention
 * range is included with JS string offsets; a token the person deleted
 * simply sends the file unmentioned.
 */
export function attachmentToPromptFile(
  attachment: ComposerAttachment,
  text: string,
  searchFrom = 0,
): PromptFileInput {
  const file: PromptFileInput = {
    uri: attachment.dataUrl ?? attachment.fileUri ?? "",
    ...(attachment.name ? { name: attachment.name } : {}),
  };
  if (attachment.token) {
    const start = text.indexOf(attachment.token, searchFrom);
    if (start >= 0) {
      file.mention = { start, end: start + attachment.token.length, text: attachment.token };
    }
  }
  return file;
}

/**
 * Absolute `file://` URI for `relativePath` inside `directory` (the
 * project folder on the server's machine). Each segment is
 * percent-encoded, `/` separators and a trailing slash (directories)
 * are kept. Windows drive and UNC directories are handled too.
 */
export function fileUriFor(directory: string, relativePath: string): string {
  const windows = /^[a-zA-Z]:[\\/]/.test(directory) || directory.startsWith("\\\\");
  const root = directory.replace(/\\/g, "/").replace(/\/+$/, "");
  const relative = relativePath.replace(/\\/g, "/").replace(/^\/+/, "");
  const joined = relative ? `${root}/${relative}` : `${root}/`;
  const encode = (path: string) =>
    path
      .split("/")
      .map((segment) => encodeURIComponent(segment))
      .join("/");
  if (windows && joined.startsWith("//")) {
    // UNC: \\host\share\… -> file://host/share/…
    return `file:${encode(joined)}`;
  }
  if (windows) {
    // C:/Users/… -> file:///C:/Users/… (drive colon stays literal)
    const [drive, ...rest] = joined.split("/");
    return `file:///${drive}/${rest.map((segment) => encodeURIComponent(segment)).join("/")}`;
  }
  return `file://${encode(joined)}`;
}

/**
 * `<img>` source for a stored file (user-message attachment or tool file
 * part), or null when there is nothing renderable: inline base64 `data`
 * becomes a data URL, a `media:<hash>` ref resolves against the server
 * (see `mediaUrl` in lib/api.ts), and already-loadable URIs pass through.
 */
export function storedFileImageSrc(file: {
  data?: string;
  mime?: string;
  uri?: string;
}): string | null {
  if (file.data && file.mime) return `data:${file.mime};base64,${file.data}`;
  const uri = file.uri?.trim();
  if (!uri) return null;
  if (uri.startsWith("media:")) {
    const hash = uri.slice("media:".length);
    return hash ? mediaUrl(hash) : null;
  }
  if (/^(data:|https?:|blob:)/.test(uri)) return uri;
  return null;
}

/** Compact binary size: `512 B`, `1.5 KB`, `20 MB`. */
export function formatAttachmentSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const rounded = unit === 0 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded} ${units[unit]}`;
}
