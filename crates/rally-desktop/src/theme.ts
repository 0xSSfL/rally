/**
 * Apply the user's pywal palette (from `~/.cache/wal/colors.json`, read by the
 * `wal_theme` Tauri command) and their font to the whole GUI.
 */

export interface WalTheme {
  background: string;
  foreground: string;
  cursor: string;
  colors: string[];
  font: string;
}

function channels(hex: string): [number, number, number] {
  const value = hex.replace("#", "");
  const full = value.length === 3 ? value.split("").map((c) => c + c).join("") : value;
  const number = Number.parseInt(full, 16);
  if (!Number.isFinite(number)) return [0, 0, 0];
  return [(number >> 16) & 255, (number >> 8) & 255, number & 255];
}

function mix(a: string, b: string, amount: number): string {
  const [r1, g1, b1] = channels(a);
  const [r2, g2, b2] = channels(b);
  const blend = (x: number, y: number): number => Math.round(x * (1 - amount) + y * amount);
  return `#${[blend(r1, r2), blend(g1, g2), blend(b1, b2)]
    .map((value) => value.toString(16).padStart(2, "0"))
    .join("")}`;
}

export function applyWalTheme(theme: WalTheme): void {
  const root = document.documentElement;
  const colors = theme.colors;
  const bg = theme.background || "#151515";
  const fg = theme.foreground || "#e2e2e2";
  const [red, green, yellow, blue] = colors;

  const variables: Record<string, string> = {
    "--bg": bg,
    "--sidebar": mix(bg, "#000000", 0.22),
    "--panel": mix(bg, fg, 0.06),
    "--panel-raised": mix(bg, fg, 0.1),
    "--raised": mix(bg, fg, 0.12),
    "--border": mix(bg, fg, 0.18),
    "--text": fg,
    "--muted": mix(fg, bg, 0.42),
    "--faint": mix(fg, bg, 0.56),
    "--accent": yellow || "#e0c37a",
    "--accent-dim": mix(bg, yellow || "#e0c37a", 0.26),
    "--accent-ink": mix(yellow || "#e0c37a", fg, 0.35),
    "--on-accent": mix(bg, "#000000", 0.2),
    "--success": green || "#a9c97c",
    "--danger": red || "#ff6b6b",
    "--warning": yellow || "#e0c37a",
    "--info": blue || "#7aa2f7",
    "--font-ui": theme.font || "monospace",
    "--font-mono": theme.font || "monospace",
  };

  for (const [name, value] of Object.entries(variables)) {
    root.style.setProperty(name, value);
  }
  root.dataset.theme = "dark";
}

export function clearWalTheme(): void {
  const root = document.documentElement;
  for (const name of [
    "--bg", "--sidebar", "--panel", "--panel-raised", "--raised", "--border",
    "--text", "--muted", "--faint", "--accent", "--accent-dim", "--accent-ink",
    "--on-accent", "--success", "--danger", "--warning", "--info",
    "--font-ui", "--font-mono",
  ]) {
    root.style.removeProperty(name);
  }
  root.dataset.theme = "light";
}
