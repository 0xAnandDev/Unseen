import fs from "node:fs";
import path from "node:path";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

// The Rust API's address while developing.
const API = "http://localhost:8080";
const DEFAULT_CSP_API_ORIGIN = "https://unseen-production-ce50eac7.up.railway.app";

/** Rewrite the single API origin in `dist/_headers` when `VITE_API_URL` is configured, so forks
 * get a strict exact-origin CSP without needing wildcards or manual edits. */
function cspHeadersPlugin(): Plugin {
  let outDir = "dist";
  return {
    name: "unseen-csp-headers",
    configResolved(config) {
      outDir = path.resolve(config.root, config.build.outDir);
    },
    closeBundle() {
      const apiUrl = (process.env.VITE_API_URL ?? "").trim();
      if (!apiUrl) return;
      let origin: string;
      try {
        origin = new URL(apiUrl).origin;
      } catch {
        return;
      }
      const headersPath = path.join(outDir, "_headers");
      if (!fs.existsSync(headersPath)) return;
      const content = fs.readFileSync(headersPath, "utf8");
      const updated = content.replaceAll(DEFAULT_CSP_API_ORIGIN, origin);
      if (updated !== content) fs.writeFileSync(headersPath, updated, "utf8");
    },
  };
}

export default defineConfig({
  plugins: [react(), cspHeadersPlugin()],
  server: {
    port: 5173,
    // Forward API calls to the Rust server. The browser only ever talks to
    // http://localhost:5173, so no CORS setup is needed while developing.
    proxy: {
      "/api": API,
      "/health": API,
    },
  },
});
