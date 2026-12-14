import { defineConfig } from "vite";

// Set by `tauri dev` when targeting a device on the network; undefined on desktop.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: ["es2022", "safari16"],
    rollupOptions: {
      // One entry per Tauri window (see src-tauri/tauri.conf.json).
      input: {
        history: "index.html",
        favorites: "favorites.html",
        welcome: "welcome.html",
        settings: "settings.html",
      },
    },
  },
});
