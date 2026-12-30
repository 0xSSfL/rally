// Paste-image extraction bench: how many clipboard shapes yield the image?
// Shapes seen across engines: Chromium fills clipboardData.files; WebKitGTK
// (Tauri on Linux) can expose the image only via clipboardData.items
// (kind "file", getAsFile()), with files empty — the v0.4.0 bug report.
// Run: node scripts/paste-image-bench.mjs
const png = new File([new Uint8Array([137, 80, 78, 71])], "", { type: "image/png" });
const shapes = {
  "files populated (Chromium)": { files: [png], items: [] },
  "items only (WebKitGTK)": {
    files: [],
    items: [{ kind: "file", type: "image/png", getAsFile: () => png }],
  },
  "files + items same image (fresh File per getAsFile)": {
    files: [png],
    items: [{ kind: "file", type: "image/png", getAsFile: () => new File([png], "", { type: "image/png" }) }],
  },
  "empty clipboardData (WebKitGTK screenshot)": { files: [], items: [] },
  "text only": {
    files: [],
    items: [{ kind: "string", type: "text/plain", getAsFile: () => null }],
  },
};

// Current v0.4.0 extraction (chat.tsx onPaste).
const current = (data) => Array.from(data.files);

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

let ok = true;
for (const [name, data] of Object.entries(shapes)) {
  const before = current(data).length;
  const after = fixed(data).length;
  const want = name === "text only" || name.startsWith("empty") ? 0 : 1; // empty shape needs native GTK read, proven on Arch
  if (after !== want) ok = false;
  console.log(`${name}: before=${before} after=${after} want=${want}`);
}
console.log(ok ? "PASS" : "FAIL");
process.exit(ok ? 0 : 1);
