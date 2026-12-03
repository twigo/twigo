import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { twigoHost } from "./devhost.ts";

// `vite --mode browser` serves the page for a browser on the development
// host (devhost.ts), whose origin allowlist names 127.0.0.1 at this port.
const BROWSER_PORT = 1431;

// monaco-editor ships its own DOMPurify, which no update of the npm package
// reaches: its `domSanitize.js` imports it by this path, in the build and in
// the dev server's pre-bundle alike.
const purify = {
  "./dompurify/dompurify.js": fileURLToPath(import.meta.resolve("dompurify")),
};

export default defineConfig(({ mode }) => ({
  plugins: [
    react(),
    tailwindcss(),
    twigoHost({
      repository: fileURLToPath(new URL("../..", import.meta.url)),
      port: BROWSER_PORT,
    }),
  ],
  resolve: {
    alias: {
      // @todo: drop this alias once monaco-worker-manager imports
      // `monaco-editor/editor/editor.worker`: its 2.0.1, the latest, asks
      // for the path below, which Monaco 0.58's `exports` do not map
      // (`./*.js` is `./esm/vs/*.js`), so monaco-yaml's worker would not build.
      "monaco-editor/esm/vs/editor/editor.worker.js":
        "monaco-editor/editor/editor.worker",
      ...purify,
    },
  },
  optimizeDeps: {
    // The dependency scan follows main.tsx into developmentHost.ts, which
    // imports this module in every mode, though only `--mode browser` serves it.
    exclude: ["virtual:twigo-host"],
    rolldownOptions: { resolve: { alias: purify } },
    include: [
      // monaco-yaml's worker imports it, and the dev server serves a worker's
      // imports as they are, so its CommonJS would not run there.
      "@twigo/kube > monaco-yaml > path-browserify",
      // The scan stops at a `?worker` import, so without this Vite finds what the worker imports as the editor opens, and reloads the page.
      "@twigo/kube > monaco-editor/esm/vs/editor/editor.worker.js",
    ],
  },
  clearScreen: false,
  // `vite build --mode bench` builds bench/index.html, the app with the
  // bench's driver, for bench/harness.sh; tauri.bench.conf.json points there.
  ...(mode === "bench"
    ? { root: "bench", build: { outDir: "../dist-bench", emptyOutDir: true } }
    : {}),
  server: {
    // devUrl in tauri.conf.json points at 1420.
    port: mode === "browser" ? BROWSER_PORT : 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
