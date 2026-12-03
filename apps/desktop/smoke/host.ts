import { randomBytes } from "node:crypto";
import { cpSync, globSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";

/**
 * The host's HOME, so that it reads nothing of the person's, and its TMPDIR,
 * where it makes the directory that holds its log until it exits.
 */
export const HOME = join(tmpdir(), "twigo-smoke");
export const TMP = join(HOME, "tmp");

/**
 * The run's token, which the page opens with in its URL's fragment and the
 * browser mode takes from its environment. The config makes it, and the
 * workers, which load the config again, find it in their environment.
 */
export const TOKEN =
  process.env.TWIGO_DEVHOST_TOKEN ?? randomBytes(32).toString("hex");
process.env.TWIGO_DEVHOST_TOKEN = TOKEN;

const KEPT = join(import.meta.dirname, "..", "test-results", "host");

export function makeHome() {
  mkdirSync(TMP, { recursive: true });
}

/** Copies the host's log out of the directory that goes with the host. */
export function keepLogs() {
  for (const file of globSync("twigo-devhost-*/logs/twigo.log", { cwd: TMP })) {
    mkdirSync(KEPT, { recursive: true });
    cpSync(
      join(TMP, file),
      join(KEPT, `${basename(dirname(dirname(file)))}.log`),
    );
  }
}
