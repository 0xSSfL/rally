/**
 * Which OpenAI connection methods can generate images.
 *
 * The GUI only sees provider/model rows from the server — it does not know
 * which sign-in method backs the OpenAI connection — so this copy states
 * the capability per method instead of claiming the current connection
 * can or cannot generate. Facts (verified against the server's OpenAI
 * sign-ins): the Codex login (legacy ChatGPT browser/device-code sign-in)
 * generates with `gpt-image-2`, an OpenAI API key generates too, and
 * "Sign in with ChatGPT" token sharing cannot — an OpenAI preview
 * limitation, not a rally setting.
 */

/** True for the OpenAI provider row (id, or a server name that says so). */
export function isOpenAiProvider(id: string | undefined, name?: string): boolean {
  if (id?.toLowerCase() === "openai") return true;
  return name?.trim().toLowerCase() === "openai";
}

/** True for a model that generates images (by id or declared output). */
export function isImageGenerationModel(model: {
  id: string;
  modelID?: string;
  capabilities?: { output?: string[] };
}): boolean {
  if (model.capabilities?.output?.includes("image")) return true;
  const id = (model.modelID ?? model.id).toLowerCase();
  return /(^|\/)(gpt-image|chatgpt-image)/.test(id);
}

export const OPENAI_IMAGE_GENERATION_TITLE = "OpenAI image generation";

export const OPENAI_IMAGE_GENERATION_LINES: readonly string[] = [
  "Always on — nothing to enable.",
  "Image generation (gpt-image-2) works when OpenAI is connected with the Codex sign-in — “Sign in with ChatGPT (Codex login)” or the device-code variant — or with an OpenAI API key.",
  "It does not work with “Sign in with ChatGPT” token sharing (API access). That is an OpenAI preview limitation, not a rally setting, so chat models can work while image generation fails.",
  "To switch: run `rally auth login` (or /connect in the TUI), choose OpenAI with the Codex login or an API key, then make that account active with `rally auth switch openai` if it is not already.",
];

/**
 * Workspace-relative path of a generated image, or null when it is not
 * safely previewable through the authenticated `fs.read` route: the saved
 * path must be an image inside the session directory (no `..` escape, no
 * sibling-prefix trick). Relative saved paths are already workspace paths.
 */
export function generatedImageRelativePath(
  directory: string | undefined,
  path: string | undefined,
): string | null {
  if (!path || !/\.(png|jpe?g|webp|gif|avif)$/i.test(path)) return null;
  const clean = (v: string) => v.replace(/\\/g, "/").replace(/\/+$/, "");
  const saved = clean(path);
  if (!saved.startsWith("/") && !/^[a-zA-Z]:\//.test(saved)) {
    return saved.split("/").includes("..") ? null : saved.replace(/^\.\//, "");
  }
  if (!directory) return null;
  const root = clean(directory);
  if (!saved.startsWith(root + "/")) return null;
  const relative = saved.slice(root.length + 1);
  return relative.split("/").includes("..") ? null : relative;
}
