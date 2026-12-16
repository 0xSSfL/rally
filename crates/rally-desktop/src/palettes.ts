/** Built-in color palettes. Values are the reference chrome tokens, names rebranded. */

export interface Palette {
  id: string;
  label: string;
  bg: string;
  surface: string;
  text: string;
  muted: string;
  border: string;
  input: string;
  accent: string;
  accentForeground: string;
  messageSurface: string;
  sidebar: string;
  error: string;
  warning: string;
}

export const PALETTES: Palette[] = [
  {
    id: "daylight", label: "Daylight",
    bg: "#fcfcfc", surface: "#ffffff", text: "#27272a", muted: "#71717b",
    border: "#e4e4e7", input: "#d4d4d8", accent: "#1b4ed8", accentForeground: "#ffffff",
    messageSurface: "#f4f4f5", sidebar: "#fafafa", error: "#fb2c36", warning: "#fe9a00",
  },
  {
    id: "midnight", label: "Midnight",
    bg: "#0a0a0a", surface: "#111111", text: "#f5f5f5", muted: "#818181",
    border: "#191919", input: "#1e1e1e", accent: "#346bf1", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
  {
    id: "orchid", label: "Orchid",
    bg: "oklch(0.982446 0.010114 325.653)", surface: "#ffffff", text: "#27272a", muted: "#71717b",
    border: "#e4e4e7", input: "#d4d4d8", accent: "oklch(0.591646 0.217985 0.584)", accentForeground: "#ffffff",
    messageSurface: "#f4f4f5", sidebar: "#fafafa", error: "#fb2c36", warning: "#fe9a00",
  },
  {
    id: "orchid-night", label: "Orchid night",
    bg: "oklch(0.22813 0.020366 307.469)", surface: "#111111", text: "#f5f5f5", muted: "#a3a3a3",
    border: "#191919", input: "#1e1e1e", accent: "oklch(0.591646 0.217985 0.584)", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
  {
    id: "grove", label: "Grove",
    bg: "#0a0a0a", surface: "#111111", text: "#f5f5f5", muted: "#818181",
    border: "#191919", input: "#1e1e1e", accent: "oklch(0.523295 0.112292 158.089)", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
  {
    id: "ocean", label: "Ocean",
    bg: "#0a0a0a", surface: "#111111", text: "#f5f5f5", muted: "#818181",
    border: "#191919", input: "#1e1e1e", accent: "oklch(0.536684 0.120219 247.01)", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
  {
    id: "ember", label: "Ember",
    bg: "#0a0a0a", surface: "#111111", text: "#f5f5f5", muted: "#818181",
    border: "#191919", input: "#1e1e1e", accent: "oklch(0.552831 0.129438 44.656)", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
  {
    id: "iris", label: "Iris",
    bg: "#0a0a0a", surface: "#111111", text: "#f5f5f5", muted: "#818181",
    border: "#191919", input: "#1e1e1e", accent: "oklch(0.525348 0.15373 294.176)", accentForeground: "#ffffff",
    messageSurface: "#141414", sidebar: "#000000", error: "#fb414a", warning: "#fe9a00",
  },
];

export function paletteById(id: string): Palette | undefined {
  return PALETTES.find((palette) => palette.id === id);
}
