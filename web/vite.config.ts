import fs from "node:fs";
import path from "node:path";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { fixtureServer } from "./dev/fixtures/server";

const outDir = path.resolve(__dirname, "../internal/dashboard/dist");
const port = process.env.BC_DASHBOARD_PORT ?? "7777";
// BC_FIXTURES=1 runs the dev server on fake data (see web/README.md). In that
// mode /api never reaches a daemon, and the fixture middleware is dev-only.
const fixtures = process.env.BC_FIXTURES === "1";

export default defineConfig({
  plugins: [
    react(),
    ...(fixtures ? [fixtureServer({ scenario: process.env.BC_FIXTURE_SCENARIO ?? "default" })] : []),
    {
      // go:embed needs dist/ to exist in a clean checkout: keep .gitkeep.
      name: "keep-gitkeep",
      apply: "build",
      closeBundle() {
        fs.writeFileSync(path.join(outDir, ".gitkeep"), "");
      },
    },
  ],
  build: {
    outDir,
    emptyOutDir: true,
    chunkSizeWarningLimit: 1200,
    // Only the app is a production entry. dev/ (fixtures, gallery) never builds.
    rollupOptions: { input: path.resolve(__dirname, "index.html") },
  },
  server: fixtures
    ? {}
    : {
        proxy: {
          "/api": {
            target: `http://127.0.0.1:${port}`,
            changeOrigin: true,
            headers: { Host: `localhost:${port}` },
          },
        },
      },
});
