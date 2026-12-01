import * as v from "valibot";
import { viewKey, type Workbench } from "@twigo/workbench";
import { parseListUri } from "../uri";

/** A list the user pinned to a space's explorer, with its filters in its URI. */
export interface PinnedList {
  readonly uri: string;
  /** The kind, as the explorer names it: `Pods`. */
  readonly title: string;
  /** What narrows it, quieter: `Failing`, `payments`. */
  readonly detail: string;
}

const PINNED = viewKey<readonly PinnedList[]>("kube.pinned", {
  version: 1,
  schema: v.array(
    v.object({ uri: v.string(), title: v.string(), detail: v.string() }),
  ),
  fallback: [],
});

/** Each space's pinned lists (ARCHITECTURE 4.4), kept with the space. */
export class PinnedLists {
  constructor(private readonly spaces: Workbench["spaces"]) {}

  get changes() {
    return this.spaces.changes;
  }

  list(space: string): readonly PinnedList[] {
    return this.spaces
      .view(space, PINNED)
      .filter(({ uri }) => parseListUri(uri) !== undefined);
  }

  has(space: string, uri: string): boolean {
    return this.list(space).some((pinned) => pinned.uri === uri);
  }

  pin(space: string, list: PinnedList): void {
    if (this.has(space, list.uri)) return;
    this.spaces.setView(space, PINNED, [...this.list(space), list]);
  }

  unpin(space: string, uri: string): void {
    this.spaces.setView(
      space,
      PINNED,
      this.list(space).filter((pinned) => pinned.uri !== uri),
    );
  }
}
