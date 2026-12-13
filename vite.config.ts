/// <reference types="vitest/config" />
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/** Record which npm packages actually end up inside the app, for the licence audit. */
function bundledPackages(): Plugin {
  return {
    name: "tekstream-bundled-packages",
    apply: "build",
    generateBundle(_options, bundle) {
      const names = new Set<string>();
      for (const out of Object.values(bundle)) {
        if (out.type !== "chunk") continue;
        const ids = [...(out.moduleIds ?? []), ...Object.keys(out.modules ?? {})];
        for (const id of ids) {
          const m = /node_modules[\\/]((?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/.exec(id.split("?")[0]);
          if (m) names.add(m[1].replace(/\\/g, "/"));
        }
      }
      this.emitFile({ type: "asset", fileName: "bundled-packages.json", source: JSON.stringify([...names].sort(), null, 2) + "\n" });
    },
  };
}

// Tauri expects a fixed port in dev and no external requests.
export default defineConfig({
  plugins: [react(), bundledPackages()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/target/**"] } },
  build: { target: "es2022", sourcemap: false, chunkSizeWarningLimit: 2500 },
  test: { environment: "node", include: ["src/**/*.test.ts"] },
});
