import { Changes } from "@twigo/workbench";
import type { Revision } from "@twigo/protocol";

const NONE: ReadonlySet<string> = new Set();

/**
 * The revisions marked in each open workload's History, by the editor's URI
 * and the revision's object name, which a rollback never renumbers.
 */
export class RevisionMarks {
  readonly changes = new Changes();
  readonly #marks = new Map<string, ReadonlySet<string>>();

  /** The marks of the revisions `revisions` lists, newest first: the only ones History draws, offers and counts. */
  listed(uri: string, revisions: readonly Revision[]): readonly string[] {
    const marked = this.#marks.get(uri) ?? NONE;
    return revisions.map(({ name }) => name).filter((name) => marked.has(name));
  }

  mark(uri: string, names: readonly string[], marked: boolean): void {
    const next = new Set(this.#marks.get(uri));
    for (const name of names) {
      if (marked) next.add(name);
      else next.delete(name);
    }
    this.#marks.set(uri, next);
    this.changes.emit();
  }

  clear(uri: string): void {
    if (this.#marks.delete(uri)) this.changes.emit();
  }

  closed(uri: string): void {
    this.#marks.delete(uri);
  }
}
