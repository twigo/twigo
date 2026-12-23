import { paintedWhen, sleep } from "./driver";
import { held, type Marks } from "./hold";

/**
 * From the space's opening to `steady.json`, so that the harness's five
 * samples of memory, 10 to 20 s after it, fall 45 to 55 s after the opening.
 */
const STEADY_AT_MS = 35_000;
/**
 * What this case waits beyond the others, so that `visible.json` falls 70 s
 * after the opening, once the home has read the last hour's writes again.
 */
const AGAIN_MS = 10_000;
const ATTENTION_WAIT_MS = 60_000;
const NOTHING = "Nothing needs attention";
const REPLACED = "replaced by";

/** What `case.json` holds for the home. */
export interface HomeResults {
  /** From the space's opening to the first frame that draws what needs attention. */
  attentionMs: number;
  /** The rows it drew, none where it says that nothing needs attention or that the failed pods were replaced. */
  items: number;
}

/**
 * The rows of the home's Needs attention, or none for its words that nothing
 * does or that the failed pods were replaced, and undefined while it draws
 * neither, or where `space` names the space whose home is on screen and
 * another's is.
 */
export function attentionRows(space?: string): number | undefined {
  if (
    space !== undefined &&
    ![...document.querySelectorAll("h1")].some(
      (heading) => heading.textContent === space,
    )
  ) {
    return undefined;
  }
  const section = document.querySelector(
    'section[aria-label="Needs attention"]',
  );
  if (!section) return undefined;
  const rows = section.querySelectorAll("li").length;
  if (rows > 0) return rows;
  const words = section.textContent;
  return words.includes(NOTHING) || words.includes(REPLACED) ? 0 : undefined;
}

/**
 * Holds the space's home, which is what shows when the space opens, and times
 * its Needs attention, whatever it shows, from `openedAt`, the time the space
 * was asked to open.
 */
export async function driveHome({
  openedAt,
  ...marks
}: Marks & { openedAt: number }): Promise<HomeResults> {
  let items = 0;
  const paintedAt = await paintedWhen(
    () => {
      const rows = attentionRows();
      if (rows === undefined) return false;
      items = rows;
      return true;
    },
    "Needs attention",
    ATTENTION_WAIT_MS,
  );
  await sleep(Math.max(0, openedAt + STEADY_AT_MS - performance.now()));
  await held(marks, () => sleep(AGAIN_MS));
  return { attentionMs: paintedAt - openedAt, items };
}
