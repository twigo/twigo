import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    sequence: { shuffle: true },
  },
});
