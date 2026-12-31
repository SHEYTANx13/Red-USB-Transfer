import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Wails serves the built assets from frontend/dist; dev proxying is done by
// the wails3 dev server in day-to-day development.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
    target: "es2022",
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
  },
} as never);
