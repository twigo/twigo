import * as v from "valibot";
import { Changes } from "../changes";
import { appKey } from "../state/keys";
import type { StateStore } from "../state/store";

const SIZE = v.fallback(
  v.optional(v.pipe(v.number(), v.gtValue(0))),
  undefined,
);

const SIZES = v.object({
  sidebar: SIZE,
  panel: SIZE,
  secondary: SIZE,
  inspector: SIZE,
});

type Sizes = v.InferOutput<typeof SIZES>;

const PART_SIZES = appKey("parts/sizes", {
  version: 1,
  schema: SIZES,
  fallback: {
    sidebar: undefined,
    panel: undefined,
    secondary: undefined,
    inspector: undefined,
  },
});

type Resizable = keyof Sizes;

/**
 * The width of each side bar and of the details beside a list, and the
 * height of the panel, once the user resized them: the app's, not a
 * space's, so switching spaces keeps the layout still, as VS Code keeps
 * sizes per profile.
 */
export class PartSizes {
  readonly changes = new Changes();
  #sizes: Sizes;

  constructor(private readonly state: StateStore) {
    this.#sizes = state.get(null, PART_SIZES);
  }

  get(part: Resizable): number | undefined {
    return this.#sizes[part];
  }

  set(part: Resizable, size: number): void {
    if (this.#sizes[part] === size) return;
    this.#sizes = { ...this.#sizes, [part]: size };
    this.state.set(null, PART_SIZES, this.#sizes);
    this.changes.emit();
  }
}
