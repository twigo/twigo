import type { Reporter } from "@playwright/test/reporter";
import { RUN, removeHome } from "./host.ts";

/**
 * Playwright calls a reporter's `onExit` once it has stopped the web server,
 * after the global teardown that keeps the host's log, so the host has gone by
 * then and its HOME can go with it.
 */
export default class Finish implements Reporter {
  onExit() {
    removeHome();
    process.stdout.write(
      `The traces of the flows that failed and the host's log are in ${RUN}\n`,
    );
    return Promise.resolve();
  }
}
