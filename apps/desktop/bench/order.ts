import {
  refuseLowPowerMode,
  untouched,
  type Measured,
  type Touches,
} from "./driver";
import type { ListProbe } from "./probe";

/**
 * The phases of a full run, which `fullRun` puts in order: each is the work of
 * one phase, or the wait for the window.
 */
export interface Steps {
  lowPowerMode: () => Promise<boolean>;
  /** The judged measures, with the window on screen and the list left as it is. */
  measure: () => Promise<{ measured: Measured; list: ListProbe }>;
  write: (name: string, value: unknown) => Promise<void>;
  /** Hides the window for the judged idle sample, which the app ends by showing it again. */
  idle: () => Promise<void>;
  /** Resolves once the window is visible again, or says why it is not. */
  back: () => Promise<void>;
  touch: (list: ListProbe) => Promise<Touches>;
  /** None where the harness asks for no sessions: the app then quits after `touch`. */
  sessions: ((rows: number) => Promise<void>) | null;
  sessionsFailed: (error: unknown) => Promise<void>;
  /** Hides the window for the sessions' idle sample, after which the app quits. */
  idleSessions: () => Promise<void>;
  quit: () => Promise<void>;
}

/**
 * The judged measures, written with the page as it was, then the hidden idle
 * sample, then the window back for the keys and the filter, which leave a row
 * with the cursor and so come after every judged measure, then the sessions or
 * the end of the run. A window that does not come back is the cause of every
 * step that needed it. Low Power Mode on before the judged measures or after
 * them fails the run: WebKit then draws at half speed, and the slow frames
 * would read as the app's own.
 */
export async function fullRun(steps: Steps): Promise<void> {
  await refuseLowPowerMode(steps.lowPowerMode);
  const { measured, list } = await steps.measure();
  await refuseLowPowerMode(steps.lowPowerMode);
  await steps.write("webview", measured);
  await steps.idle();
  const back = steps.back();
  const touched = await back.then(() => steps.touch(list)).catch(untouched);
  await steps.write("touches", touched);
  const { sessions } = steps;
  if (sessions === null) {
    await steps.quit();
    return;
  }
  await back.then(() => sessions(measured.rows)).catch(steps.sessionsFailed);
  await steps.idleSessions();
}
