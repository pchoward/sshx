import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Monaco without the TypeScript/CSS/HTML language services and the LSP client
// (≈ 10 MB of workers): those languages keep syntax colouring; JSON keeps validation.
const monacoStub = decodeURIComponent(new URL("./src/lib/stubs/empty.ts", import.meta.url).pathname).replace(/^\/([A-Za-z]:)/, "$1");
const monacoLeftOut = [
  /^\.\/languages\/features\/(typescript|css|html)\/register\.js$/,
  /^\.\.\/external\/monaco-lsp-client\/out\/index\.js$/,
];

// Tauri expects a fixed port and no clearing of its output.
export default defineConfig({
  plugins: [react()],
  resolve: { alias: monacoLeftOut.map((find) => ({ find, replacement: monacoStub })) },
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/research/**"] } },
  build: { target: "es2022", sourcemap: false, chunkSizeWarningLimit: 2000 },
  test: { environment: "jsdom", include: ["src/**/*.test.ts"] },
});
