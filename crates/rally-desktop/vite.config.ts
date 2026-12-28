import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";

import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { TanStackRouterVite } from "@tanstack/router-plugin/vite";

// GUI build stamp for the service handshake (lib/serviceVersion.ts):
// package version plus the release workflow's RALLY_BUILD_VERSION, or
// the git commit for local builds. Either may be absent; the GUI then
// reports version only and relies on capabilities.
const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8")) as {
  version: string;
};
function guiBuild(): string {
  if (process.env.RALLY_BUILD_VERSION) return process.env.RALLY_BUILD_VERSION;
  try {
    const commit = execSync("git rev-parse --short HEAD", { encoding: "utf8" }).trim();
    return commit ? `${pkg.version}+${commit}` : "";
  } catch {
    return "";
  }
}

export default defineConfig({
  define: {
    __RALLY_GUI_VERSION__: JSON.stringify(pkg.version),
    __RALLY_GUI_BUILD__: JSON.stringify(guiBuild()),
  },
  plugins: [
    react(),
    tailwindcss(),
    TanStackRouterVite({
      target: "react",
      routesDirectory: "./src-react/routes",
      generatedRouteTree: "./src-react/routeTree.gen.ts",
      autoCodeGeneration: true,
    }),
  ],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "127.0.0.1",
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    // Skip the gzip-size report: it only feeds the build log, and computing it
    // costs a few hundred ms per build. Minify/sourcemap stay at Vite defaults
    // (esbuild, no sourcemaps). Measured 2026-12-28: dist is ~2.07 MB either
    // way; manualChunks and assetsInlineLimit: 0 both made it slightly larger
    // (embedded Tauri assets get no HTTP-cache benefit from chunk splitting).
    reportCompressedSize: false,
  },
});
