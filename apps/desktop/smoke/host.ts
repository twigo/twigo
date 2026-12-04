import { randomBytes } from "node:crypto";
import { cpSync, globSync, mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";

/**
 * The run's own directory, mode 0700 and outside the repository, so that
 * nothing Vite serves reaches it: the traces record the page's URL, and its
 * fragment holds the token. `TWIGO_SMOKE_DIR` names it where something must
 * find it, as CI does to upload it; else the name is made here, from random
 * bytes. `makeHome` makes the directory, which the config calls once it has
 * checked what the run needs, so that a refused start leaves nothing. The
 * config names it, and the workers, which load the config again, find it in
 * their environment.
 */
process.env.TWIGO_SMOKE_DIR ??= join(
  tmpdir(),
  `twigo-smoke-${randomBytes(8).toString("hex")}`,
);
export const RUN = process.env.TWIGO_SMOKE_DIR;

/** Where Playwright keeps the traces; it empties it as a run starts. */
export const TRACES = join(RUN, "traces");

/**
 * The host's HOME, so that it reads nothing of the person's, and its TMPDIR,
 * where it makes the directory that holds its log until it exits.
 */
export const HOME = join(RUN, "home");
export const TMP = join(HOME, "tmp");

const KEPT = join(RUN, "host");

/**
 * The run's token, which the page opens with in its URL's fragment and the
 * browser mode takes from its environment. The config makes it, and the
 * workers, which load the config again, find it in their environment.
 */
export const TOKEN =
  process.env.TWIGO_DEVHOST_TOKEN ?? randomBytes(32).toString("hex");
process.env.TWIGO_DEVHOST_TOKEN = TOKEN;

/** Makes the run's directory, with the host's HOME and TMPDIR in it. */
export function makeHome() {
  mkdirSync(TMP, { recursive: true, mode: 0o700 });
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

/** Removes what a person reads nothing in after a run, the host's HOME and TMPDIR. */
export function removeHome() {
  rmSync(HOME, { recursive: true, force: true });
}
