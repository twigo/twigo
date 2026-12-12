import { sleep, VISIBLE_MS } from "./driver";

/** Longer than the harness's settling and its five samples of memory, 18 s together, which nothing checks. */
export const MEMORY_MS = 25_000;

/** The files the harness waits for, each written by the case once the page is where its phase begins. */
export interface Marks {
  steady: () => Promise<void>;
  visible: () => Promise<void>;
}

/**
 * What every case does once what it measures is on screen: `steady` for the
 * harness to sample memory, then `during` where the case has work to do in the
 * window the harness samples memory in, then `visible` for the harness to read
 * the API server and sample CPU with the window on screen, and the sleep that
 * CPU sample runs through.
 */
export async function held(
  { steady, visible }: Marks,
  during?: () => Promise<void>,
): Promise<void> {
  await steady();
  await during?.();
  await sleep(MEMORY_MS);
  await visible();
  await sleep(VISIBLE_MS);
}
