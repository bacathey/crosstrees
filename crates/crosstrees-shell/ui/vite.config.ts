import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port; see tauri.conf.json (devUrl).
// `defineConfig` from vitest/config lets this one file serve both `vite
// build` (production) and `vitest` (tests); the `test` key is ignored by the
// build.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
  envPrefix: ["VITE_", "TAURI_"],
  build: {
    target: "es2021",
    sourcemap: !!process.env.TAURI_DEBUG,
  },
  test: {
    setupFiles: ["./src/testSetup.ts"],
  },
});