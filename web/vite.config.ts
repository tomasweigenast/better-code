import fs from "node:fs";
import path from "node:path";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const outDir = path.resolve(__dirname, "../internal/dashboard/dist");
const port = process.env.BC_DASHBOARD_PORT ?? "7777";

export default defineConfig({
  plugins: [
    react(),
    {
      // go:embed needs dist/ to exist in a clean checkout: keep .gitkeep.
      name: "keep-gitkeep",
      closeBundle() {
        fs.writeFileSync(path.join(outDir, ".gitkeep"), "");
      },
    },
  ],
  build: { outDir, emptyOutDir: true, chunkSizeWarningLimit: 1200 },
  server: {
    proxy: {
      "/api": {
        target: `http://127.0.0.1:${port}`,
        changeOrigin: true,
        headers: { Host: `localhost:${port}` },
      },
    },
  },
});
