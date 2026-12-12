import type { Workbench } from "@twigo/workbench";
import { paintedWhen, sleep } from "./driver";
import { held, type Marks } from "./hold";
import { attentionRows } from "./home";

const OPEN = "workbench.action.quickOpen";
/** From the first open's rows painted, which the person's second ⌘P comes after. */
const WARM_AFTER_MS = 5_000;
/**
 * Longer than the harness takes to read the API server's metrics once it sees
 * `steady.json`, which it looks for each second, so that the first open falls
 * after the first snapshot.
 */
const SNAPSHOT_MS = 3_000;
const HOME_WAIT_MS = 60_000;
const ROWS_WAIT_MS = 30_000;
const CLOSE_WAIT_MS = 5_000;
const FIELD = '[role="combobox"][aria-label="Quick access"]';
const ROWS = '[role="listbox"][aria-label="Suggestions"] [role="option"]';

export interface Opening {
  /** From the key's press to the first frame that draws a row. */
  firstRowsMs: number;
  /** The rows drawn in that frame. */
  rows: number;
}

/** What `case.json` holds for `palette`. */
export interface PaletteResults {
  cold: Opening;
  warm: Opening;
}

/** Presses the key that opens quick access, as the shell's listener takes it, and times its first rows. */
async function opened(
  workbench: Pick<Workbench, "keybindings">,
): Promise<Opening> {
  const press = workbench.keybindings.primary(OPEN)?.presses[0];
  if (!press) throw new Error(`${OPEN} has no key`);
  const pressed = performance.now();
  (document.activeElement ?? document.body).dispatchEvent(
    new KeyboardEvent("keydown", {
      code: press.code,
      ctrlKey: press.ctrl,
      shiftKey: press.shift,
      altKey: press.alt,
      metaKey: press.meta,
      bubbles: true,
      cancelable: true,
    }),
  );
  let rows = 0;
  const paintedAt = await paintedWhen(
    () => {
      rows = document.querySelectorAll(ROWS).length;
      return rows > 0;
    },
    "rows of quick access",
    ROWS_WAIT_MS,
  );
  return { firstRowsMs: paintedAt - pressed, rows };
}

/** Presses Escape in the field, as a person does, and waits for quick access to be gone. */
async function closed(): Promise<void> {
  const field = document.querySelector(FIELD);
  if (!field) throw new Error("quick access is not open");
  field.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "Escape",
      code: "Escape",
      bubbles: true,
      cancelable: true,
    }),
  );
  await paintedWhen(
    () => document.querySelector(FIELD) === null,
    "quick access closed",
    CLOSE_WAIT_MS,
  );
}

/**
 * Opens quick access with its key on the home, once the home has painted: the
 * first open of the launch, and again 5 s after its rows. `steady` comes
 * before the first, for the harness to read the API server's metrics there.
 */
export async function drivePalette(
  workbench: Pick<Workbench, "keybindings">,
  marks: Marks,
): Promise<PaletteResults> {
  await paintedWhen(
    () => attentionRows() !== undefined,
    "Needs attention",
    HOME_WAIT_MS,
  );
  let results: PaletteResults | undefined;
  await held(marks, async () => {
    await sleep(SNAPSHOT_MS);
    const cold = await opened(workbench);
    await closed();
    await sleep(WARM_AFTER_MS);
    const warm = await opened(workbench);
    await closed();
    results = { cold, warm };
  });
  if (!results) throw new Error("quick access was not opened");
  return results;
}
