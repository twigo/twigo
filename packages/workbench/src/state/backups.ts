import type { KeyFamily, KeyScope } from "./keys";
import type { ScopeOf, StateStore } from "./store";

const BACKUP_AFTER_MS = 300;

/**
 * The backups of unsaved texts in the state, one key of a family for each
 * (ARCHITECTURE 4.3): each is written a pause after its text last changed,
 * as typing changes it once per key, so a save writes the one that changed,
 * and is taken away once the text has none to keep.
 */
export class Backups<T, S extends KeyScope> {
  readonly #timers = new Map<string, ReturnType<typeof setTimeout>>();

  constructor(
    private readonly state: StateStore,
    private readonly family: KeyFamily<T | undefined, S>,
  ) {}

  /** The backups the scope holds that read, by what follows the family's prefix. */
  stored(scope: ScopeOf<S>): (readonly [string, T])[] {
    return this.state.suffixes(scope, this.family).flatMap((suffix) => {
      const value = this.state.get(scope, this.family.of(suffix));
      return value === undefined ? [] : [[suffix, value] as const];
    });
  }

  /** A pause after the last call for `suffix`, writes what `read` gives then, or takes the backup away where it gives nothing. */
  changed(scope: ScopeOf<S>, suffix: string, read: () => T | undefined): void {
    const id = JSON.stringify([scope, suffix]);
    clearTimeout(this.#timers.get(id));
    this.#timers.set(
      id,
      setTimeout(() => {
        this.#timers.delete(id);
        const key = this.family.of(suffix);
        const value = read();
        if (value === undefined) this.state.remove(scope, key);
        else this.state.set(scope, key, value);
      }, BACKUP_AFTER_MS),
    );
  }
}
