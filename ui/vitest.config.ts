import { defineConfig } from "vitest/config";

export default defineConfig({
  esbuild: { jsx: "automatic" },
  define: { __APP_VERSION__: '"0.0.0"' },
  test: { environment: "jsdom", globals: true, include: ["tests/**/*.test.tsx"] },
});
