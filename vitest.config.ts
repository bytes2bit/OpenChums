import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["packages/*/test/**/*.test.ts", "connectors/*/test/**/*.test.ts", "scripts/test/**/*.test.ts"],
    passWithNoTests: true,
    environment: "node",
    // Default checks are offline: no live engine unless explicitly opted in.
    env: { OPENCHUMS_LIVE_ENGINE: process.env.OPENCHUMS_LIVE_ENGINE ?? "" },
  },
});
