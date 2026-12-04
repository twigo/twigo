import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build, type Rolldown } from "vite";
import { beforeAll, expect, test, vi } from "vitest";

const PURIFY =
  /\.version\s*=\s*["'`]([\d.]+)["'`]\s*[,;]\s*[\w$]+\.removed\s*=\s*\[\]/g;

const SOCKET_PROTOCOLS = /["'`]twigo["'`]\s*,\s*[`"']token\./;

const versions = (code: string) =>
  [...code.matchAll(PURIFY)].map(([, version]) => version);

let chunks: Rolldown.OutputChunk[] = [];

beforeAll(async () => {
  vi.stubEnv("NODE_ENV", "production");
  try {
    const built = await build({
      root: join(import.meta.dirname, ".."),
      mode: "production",
      logLevel: "silent",
      build: { write: false },
    });
    chunks = (Array.isArray(built) ? built : [built])
      .flatMap((result) => ("output" in result ? result.output : []))
      .flatMap((file) => (file.type === "chunk" ? [file] : []));
  } finally {
    vi.unstubAllEnvs();
  }
}, 60_000);

test("the release bundle holds no development transport", () => {
  expect(chunks.length).toBeGreaterThan(0);
  expect(chunks.map((chunk) => chunk.fileName)).not.toContainEqual(
    expect.stringMatching(/socket|developmentHost/),
  );
  for (const { code } of chunks) {
    expect(code).not.toContain("virtual:twigo-host");
    expect(code).not.toMatch(SOCKET_PROTOCOLS);
    expect(code).not.toContain("jsxDEV");
  }
});

test("the bundle's only DOMPurify, which Monaco sanitizes with, is the npm package", () => {
  const npm = versions(
    readFileSync(fileURLToPath(import.meta.resolve("dompurify")), "utf8"),
  );
  expect(npm).toHaveLength(1);
  expect(versions(chunks.map(({ code }) => code).join("\n"))).toEqual(npm);
});
