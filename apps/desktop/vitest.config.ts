import { defineConfig } from "vitest/config";

const HOST = "virtual:twigo-host";

export default defineConfig({
  plugins: [
    {
      // What devhost.ts serves in `vite --mode browser`, with a fixed address.
      name: "twigo-host",
      resolveId: (id) => (id === HOST ? `\0${HOST}` : undefined),
      load: (id) =>
        id === `\0${HOST}`
          ? `export default ${JSON.stringify({ url: "ws://127.0.0.1:4000" })};`
          : undefined,
    },
  ],
  test: {
    environment: "jsdom",
    sequence: { shuffle: true },
  },
});
