import type { Workbench } from "@twigo/workbench";
import { paintedWhen } from "./driver";
import type { Marks } from "./hold";
import { attentionRows } from "./home";
import { execute } from "./sessions";

/** How the second context of `background` is named after the first, which `bench/harness.sh` writes. */
export const BACKGROUND_SUFFIX = "-background";
/**
 * How long the window stays hidden: the harness's 5 s of settling and 180 s
 * of CPU time, the samples' own time and 10 s over.
 */
export const HIDDEN_S = 195;
const HOME_WAIT_MS = 60_000;

/** The context whose space the case shows, the one that is not the copy. */
export function foregroundOf(names: readonly string[]): string | undefined {
  return names.find((name) => !name.endsWith(BACKGROUND_SUFFIX));
}

/** What `case.json` holds for `background`. */
export interface BackgroundResults {
  context: string;
  /** From asking the app to open it to its home's Needs attention painted. */
  homeMs: number;
}

async function homePainted(space: string): Promise<number> {
  return paintedWhen(
    () => attentionRows(space) !== undefined,
    `Needs attention of the home of ${space}`,
    HOME_WAIT_MS,
  );
}

/**
 * Opens the copy of the first context as a space once the first space's home
 * is up, waits for its home to paint, and goes back to the first space as ⌘1
 * does, whose home then shows for the harness's sample while the window is
 * hidden. `steady` is called once the first space is back.
 */
export async function driveBackground(
  workbench: Pick<Workbench, "catalog" | "commands" | "keys" | "spaces">,
  { space, steady }: { space: string } & Pick<Marks, "steady">,
): Promise<BackgroundResults> {
  const first = workbench.spaces.get(space);
  if (!first) throw new Error(`no space ${space}`);
  await homePainted(first.name);
  const copy = workbench.catalog.list
    ?.map(({ name }) => name)
    .find((name) => name.endsWith(BACKGROUND_SUFFIX));
  if (!copy) {
    throw new Error(`the catalog lists no context named …${BACKGROUND_SUFFIX}`);
  }
  const asked = performance.now();
  const background = await workbench.spaces.open(copy);
  const paintedAt = await homePainted(background.name);
  const place = workbench.spaces.list.findIndex(({ id }) => id === space) + 1;
  if (place < 1 || place > 9) {
    throw new Error(`${first.name} is not among the first nine spaces`);
  }
  await execute(workbench, `workbench.action.selectSpace${String(place)}`);
  await homePainted(first.name);
  await steady();
  return { context: copy, homeMs: paintedAt - asked };
}
