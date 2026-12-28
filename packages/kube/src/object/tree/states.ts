import * as v from "valibot";
import { appKey, Changes, type StateStore } from "@twigo/workbench";
import type { Viewport } from "./places";

export type TreeAs = "tree" | "list";

const SHOWN_AS = appKey<TreeAs>("tree/view", {
  version: 1,
  schema: v.picklist(["tree", "list"]),
  fallback: "tree",
});

interface Looked {
  /** The open object: the inspector moving to another starts anew. */
  readonly root: string;
  readonly folds: ReadonlyMap<string, boolean>;
  readonly view: Viewport | undefined;
}

const unfolded: ReadonlyMap<string, boolean> = new Map();

/**
 * How trees are shown: as a tree or a list, one choice for every object, which
 * is kept; and by the URI of the editor each is in, what the person folded and
 * where they looked, which lasts as long as the editor.
 */
export class TreeStates {
  readonly changes = new Changes();
  readonly #looked = new Map<string, Looked>();

  constructor(private readonly state: StateStore) {}

  as(): TreeAs {
    return this.state.get(null, SHOWN_AS);
  }

  showAs(as: TreeAs): void {
    this.state.set(null, SHOWN_AS, as);
    this.changes.emit();
  }

  #of(uri: string, root: string): Looked {
    const looked = this.#looked.get(uri);
    return looked?.root === root
      ? looked
      : { root, folds: unfolded, view: undefined };
  }

  /** What the person folded or opened in the tree of `root`, by card. */
  folds(uri: string, root: string): ReadonlyMap<string, boolean> {
    return this.#of(uri, root).folds;
  }

  fold(uri: string, root: string, id: string, folded: boolean): void {
    const looked = this.#of(uri, root);
    const folds = new Map(looked.folds).set(id, folded);
    this.#looked.set(uri, { ...looked, folds });
    this.changes.emit();
  }

  view(uri: string, root: string): Viewport | undefined {
    return this.#of(uri, root).view;
  }

  /** Nothing draws from where the person looks but the canvas itself. */
  look(uri: string, root: string, view: Viewport): void {
    this.#looked.set(uri, { ...this.#of(uri, root), view });
  }

  closed(uri: string): void {
    this.#looked.delete(uri);
  }
}
