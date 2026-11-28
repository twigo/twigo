import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import { expect, test } from "vitest";

const PURIFY =
  /\.version\s*=\s*["'`]([\d.]+)["'`]\s*[,;]\s*[\w$]+\.removed\s*=\s*\[\]/g;

const versions = (code: string) =>
  [...code.matchAll(PURIFY)].map(([, version]) => version);

test("the bundle's only DOMPurify, which Monaco sanitizes with, is the npm package", async () => {
  const npm = versions(
    readFileSync(fileURLToPath(import.meta.resolve("dompurify")), "utf8"),
  );
  const built = await build({
    root: join(import.meta.dirname, ".."),
    mode: "production",
    logLevel: "silent",
    build: { write: false },
  });
  const code = (Array.isArray(built) ? built : [built])
    .flatMap((result) => ("output" in result ? result.output : []))
    .flatMap((file) => (file.type === "chunk" ? [file.code] : []))
    .join("\n");
  expect(npm).toHaveLength(1);
  expect(versions(code)).toEqual(npm);
}, 60_000);
