import { Changes } from "@twigo/workbench";
import type { Viewport } from "./places";

interface Looked {
  /** The open object: the inspector moving to another starts anew. */
  readonly root: string;
  readonly folds: ReadonlyMap<string, boolean>;
  readonly view: Viewport | undefined;
}

const unfolded: ReadonlyMap<string, boolean> = new Map();

/**
 * By the URI of the editor each tree is in, what the person folded in it and
 * where they looked, which lasts as long as the editor.
 */
export class TreeStates {
  readonly changes = new Changes();
  readonly #looked = new Map<string, Looked>();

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
