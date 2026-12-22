import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The mock service's bootstrap (gallery, screen tour, tests) answers with the
// workspace version and the upstream release this tree is ported from, read
// here so neither is copied by hand into the fixtures.
const root = resolve(import.meta.dirname, "../../..");
function field(text: string, name: string): string {
  const found = new RegExp(`^${name} = "([^"]*)"`, "m").exec(text);
  if (!found?.[1]) throw new Error(`build info: ${name} is missing`);
  return found[1];
}
const cargo = readFileSync(resolve(root, "Cargo.toml"), "utf8");
const upstream = readFileSync(resolve(root, "UPSTREAM.toml"), "utf8");
const buildInfo = {
  version: field(cargo.slice(cargo.indexOf("[workspace.package]")), "version"),
  upstream: {
    name: field(upstream, "name"),
    version: field(upstream, "version"),
    commit: field(upstream, "commit"),
    date: field(upstream, "date"),
  },
};

// Tauri serves the built files from ui/dist; the dev server must sit on the
// port tauri.conf.json's devUrl names.
//
// Three entries: index.html (the app), host.html (the SECS 2R Host shell's
// window, ADR 0018) and gallery.html (the screen gallery, docs/DESIGN.md §7).
// `vite build` builds all three; `vite build --mode app` (npm run build,
// which Tauri runs) builds the app and the shell's page alone so the gallery
// and its fixtures never ship in the installer.
const shipped = { main: resolve(import.meta.dirname, "index.html"), host: resolve(import.meta.dirname, "host.html") };

export default defineConfig(({ mode }) => ({
  plugins: [react()],
  define: { __BUILD_INFO__: JSON.stringify(buildInfo) },
  clearScreen: false,
  // The rail reads its logos from outside this package (src/app/logo.ts):
  // upstream's from the upstream tree, SECS 2R's own from the icons folder.
  server: { host: "127.0.0.1", port: 1420, strictPort: true, fs: { allow: [import.meta.dirname, resolve(root, "src/secs/wizard/assets"), resolve(import.meta.dirname, "../icons/logo")] } },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
    // Both windows load pictures only from their own files (`img-src 'self'`,
    // tauri.conf.json), so a small one written into the script as a data: URL
    // would not be drawn (audit #266 TD-389).
    assetsInlineLimit: 0,
    rollupOptions: {
      input: mode === "app" ? shipped : { ...shipped, gallery: resolve(import.meta.dirname, "gallery.html") },
      // The libraries and the two catalogs go in their own chunks so no chunk
      // passes the 500 kB warning. All are static imports: the app still
      // loads at once, with nothing lazy to wait for.
      output: {
        codeSplitting: {
          groups: [
            { name: "vendor", test: /node_modules/ },
            { name: "catalogs", test: /src[\\/]i18n[\\/][a-z]+\.json$/ },
          ],
        },
      },
    },
  },
  test: {
    // DOM tests opt in with a `@vitest-environment happy-dom` docblock.
    environment: "node",
    include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
    setupFiles: ["src/test/setup.ts"],
  },
}));
