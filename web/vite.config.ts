import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// The Rust API's address while developing.
const API = "http://localhost:8080";

export default defineConfig({
  plugins: [react()],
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
