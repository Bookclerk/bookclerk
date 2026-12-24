import path from "node:path";
import { configDefaults, defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  build: {
    // The npm packages in the bundle with their license texts, which
    // `cargo package-notices` puts into the packages' notices.
    license: { fileName: "third-party-licenses.json" },
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  test: {
    // Vitest blanks CSS by default; src/fonts.test.ts reads index.css?raw.
    css: { include: [/index\.css/] },
    // Playwright's visual checks (`npm run test:visual`), not Vitest suites.
    exclude: [...configDefaults.exclude, "visual/**"],
  },
  server: {
    port: 5173,
    proxy: {
      "/api/portal": "http://127.0.0.1:8787",
      // The live socket: the daemon checks Origin against this dev host.
      "/api/live": { target: "ws://127.0.0.1:8787", ws: true },
      "/api": "http://127.0.0.1:8787",
      "/invite": "http://127.0.0.1:8787",
      "/health": "http://127.0.0.1:8787",
      "/status": "http://127.0.0.1:8787",
      "/jobs": "http://127.0.0.1:8787",
      "/scan": "http://127.0.0.1:8787",
      "/acquire": "http://127.0.0.1:8787",
    },
  },
});
