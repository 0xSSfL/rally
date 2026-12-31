// Paste-image extraction bench: how many clipboard shapes yield the image?
// Shapes seen across engines: Chromium fills clipboardData.files; WebKitGTK
// (Tauri on Linux) can expose the image only via clipboardData.items
// (kind "file", getAsFile()), with files empty — the v0.4.0 bug report.
// Run: node scripts/paste-image-bench.mjs
const png = new File([new Uint8Array([137, 80, 78, 71])], "", { type: "image/png" });
const shapes = {
  "files populated (Chromium)": { files: [png], items: [], types: ["image/png"] },
  "items only (WebKitGTK)": {
    files: [],
    items: [{ kind: "file", type: "image/png", getAsFile: () => png }], types: ["image/png"],
  },
  "files + items same image (fresh File per getAsFile)": {
    files: [png],
    items: [{ kind: "file", type: "image/png", getAsFile: () => new File([png], "", { type: "image/png" }) }],
  },
  "empty clipboardData (WebKitGTK screenshot)": { files: [], items: [], types: [] },
  "text only": {
    files: [],
    items: [{ kind: "string", type: "text/plain", getAsFile: () => null }], types: ["text/plain"],
  },
  "advertised image beside text (browser Copy Image)": {
    files: [], items: [], types: ["image/png", "text/plain"], text: "alt text",
  },
  "unsupported BMP file (needs GTK conversion)": {
    files: [new File([new Uint8Array([66, 77])], "a.bmp", { type: "image/bmp" })], items: [], types: ["image/bmp"],
  },
  "copied image file (text/uri-list)": {
    files: [], items: [], types: ["text/uri-list", "text/plain"], uriList: "file:///home/me/shot.png",
  },
  "copied MP3 file (text/uri-list)": {
    files: [], items: [], types: ["text/uri-list", "text/plain"], uriList: "file:///home/me/song.mp3",
  },
};

// v0.4.0 extraction (chat.tsx onPaste): files only, no native fallback
// when text is present, unsupported images rejected, uri-list pasted as
// text. Counts attachments the user ends up with.
const current = (data) => {
  const files = Array.from(data.files ?? []);
  return files.filter((f) => ["image/png", "image/jpeg", "image/gif", "image/webp"].includes(f.type)).length;
};

// Fixed extraction lives in src-react/lib/attachments.ts (clipboardFiles);
// mirrored here so the bench stays dependency-free. Keep in sync.
const fixed = (data) => {
  const files = Array.from(data.files ?? []);
  if (files.length > 0) return files;
  for (const item of Array.from(data.items ?? [])) {
    if (item.kind !== "file") continue;
    const file = item.getAsFile?.();
    if (file) files.push(file);
  }
  return files;
};

// Fixed decision (lib/attachments pasteNeedsNativeImage + uriListAttachments
// + isUnsupportedImageFile, mirrored): native GTK read for empty /
// advertised-image / image-uri / unsupported-image pastes, uri-list
// attachment for copied audio, files otherwise.
const fixedDecision = (data) => {
  const files = fixed(data);
  const types = data.types ?? [];
  const uri = data.uriList ?? "";
  const unsupportedImage = files.length > 0 && files.every((f) => f.type.startsWith("image/") && !["image/png", "image/jpeg", "image/gif", "image/webp"].includes(f.type));
  if (unsupportedImage) return 1; // native conversion
  if (files.length > 0) return files.length;
  if (types.length === 0 || types.some((t) => t.startsWith("image/")) || /\.(png|jpe?g|gif|webp)(\?|#|$)/i.test(uri)) return 1; // native read
  if (/\.(mp3|wav|ogg|flac|m4a)(\?|#|$)/i.test(uri)) return 1; // uri-list attachment
  return 0;
};

let ok = true;
for (const [name, data] of Object.entries(shapes)) {
  const before = current(data);
  const after = fixedDecision(data);
  const want = name === "text only" ? 0 : 1; // empty shape resolves via native GTK read, proven on Arch
  if (after !== want) ok = false;
  console.log(`${name}: before=${before} after=${after} want=${want}`);
}
console.log(ok ? "PASS" : "FAIL");
process.exit(ok ? 0 : 1);
