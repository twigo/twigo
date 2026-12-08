import type { Backend, StateEntry, StateSnapshot } from "@twigo/protocol";
import {
  readStored,
  writeStored,
  type KeyFamily,
  type KeyScope,
  type StateKey,
} from "./keys";

/** Where a value lives: a space's id, or `null` for the whole app (ARCHITECTURE 4.8). */
export type StateScope = string | null;

export type ScopeOf<S extends KeyScope> = S extends "app" ? null : string;

/**
 * The UI's state, read once at startup and kept in memory, so reads are
 * synchronous. Each change goes to Rust at once: macOS can end the app
 * without asking the webview, and Rust writes what it holds as it exits.
 * One `state_set` is in flight at a time, so writes land in order, and
 * changes made meanwhile go together in the next.
 */
export class StateStore {
  readonly #app: Map<string, string>;
  readonly #spaces = new Map<string, Map<string, string>>();
  readonly #pending = new Map<string, StateEntry>();
  #sending: Promise<void> | undefined;

  private constructor(
    private readonly backend: Backend,
    snapshot: StateSnapshot,
    private readonly onError: (error: unknown) => void,
  ) {
    this.#app = new Map(Object.entries(snapshot.app));
    for (const [space, values] of Object.entries(snapshot.spaces)) {
      this.#spaces.set(space, new Map(Object.entries(values)));
    }
  }

  static async load(
    backend: Backend,
    onError: (error: unknown) => void,
  ): Promise<StateStore> {
    const snapshot = await backend.invoke("state_load", null);
    return new StateStore(backend, snapshot, onError);
  }

  /**
   * The value stored under `key`, as its version, migrations and schema read
   * it, or the key's fallback when none is stored or it does not read.
   */
  get<T, S extends KeyScope>(scope: ScopeOf<S>, key: StateKey<T, S>): T {
    const read = this.#read(scope, key);
    return read ? read.value : key.fallback;
  }

  /** Whether a value that reads is stored under `key`. */
  has<T, S extends KeyScope>(scope: ScopeOf<S>, key: StateKey<T, S>): boolean {
    return this.#read(scope, key) !== undefined;
  }

  /** Whether something is stored under `key` that its version, migrations and schema do not read. */
  unreadable<T, S extends KeyScope>(
    scope: ScopeOf<S>,
    key: StateKey<T, S>,
  ): boolean {
    return (
      this.#values(scope).has(key.name) && this.#read(scope, key) === undefined
    );
  }

  /** Stores `value` under `key` at its version; `undefined` stores `null`. */
  set<T, S extends KeyScope>(
    scope: ScopeOf<S>,
    key: StateKey<T, S>,
    value: T,
  ): void {
    const text = writeStored(key, value);
    const values = this.#values(scope);
    if (values.get(key.name) === text) return;
    values.set(key.name, text);
    this.#queue({ space: scope, key: key.name, value: text });
  }

  remove<T, S extends KeyScope>(scope: ScopeOf<S>, key: StateKey<T, S>): void {
    if (!this.#values(scope).delete(key.name)) return;
    this.#queue({ space: scope, key: key.name, value: null });
  }

  /** What follows the family's prefix in the name of each key it has stored in the scope. */
  suffixes<T, S extends KeyScope>(
    scope: ScopeOf<S>,
    family: KeyFamily<T, S>,
  ): string[] {
    return [...this.#values(scope).keys()]
      .filter((name) => name.startsWith(family.prefix))
      .map((name) => name.slice(family.prefix.length));
  }

  /** Resolves once every change so far has reached the backend or failed. */
  async settled(): Promise<void> {
    await this.#sending;
  }

  #values(scope: StateScope): Map<string, string> {
    if (scope === null) return this.#app;
    let values = this.#spaces.get(scope);
    if (!values) {
      values = new Map();
      this.#spaces.set(scope, values);
    }
    return values;
  }

  #read<T, S extends KeyScope>(
    scope: StateScope,
    key: StateKey<T, S>,
  ): { readonly value: T } | undefined {
    const text = this.#values(scope).get(key.name);
    return text === undefined ? undefined : readStored(key, JSON.parse(text));
  }

  #queue(entry: StateEntry): void {
    this.#pending.set(JSON.stringify([entry.space, entry.key]), entry);
    this.#sending ??= this.#send();
  }

  async #send(): Promise<void> {
    // Changes made in the same task go together.
    await Promise.resolve();
    while (this.#pending.size > 0) {
      const batch = [...this.#pending.values()];
      this.#pending.clear();
      try {
        await this.backend.invoke("state_set", batch);
      } catch (error) {
        this.onError(error);
      }
    }
    this.#sending = undefined;
  }
}
