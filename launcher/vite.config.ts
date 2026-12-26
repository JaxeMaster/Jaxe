import { readFileSync } from "node:fs";
import { defineConfig } from "vite";

// `pnpm preview` serves the built page under the content security policy it gets in the app.
const { app } = JSON.parse(readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url), "utf8"));
const address = { port: 1420, strictPort: true, host: "127.0.0.1" };

// Tauri serves the built files itself; the dev server is for `pnpm tauri dev` and for the preview in a browser.
export default defineConfig({
  clearScreen: false,
  server: address,
  preview: { ...address, headers: { "Content-Security-Policy": app.security.csp } },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true, assetsInlineLimit: 0 },
});
