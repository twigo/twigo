import type { Tone } from "@twigo/ui";
import { Changes } from "../changes";
import type { ErrorLike } from "../errors";

/**
 * A count of what fails in a space, above zero, drawn in its row in the
 * error tone, with what it counts in words for the row's name and tooltip
 * (`2 pods failing`) and what it leaves out for the tooltip, or why the space
 * has none.
 */
export type SpaceCount =
  | {
      readonly count: number;
      readonly words: string;
      readonly uncounted?: string;
    }
  | { readonly uncounted: string };

/**
 * How what runs in a space stands, as the bar under the active cluster's
 * name draws it, and in words for the bar's name:
 * `412 pods, 3 failing, 1 pending`.
 */
export interface SpaceHealth {
  readonly failing: number;
  readonly pending: number;
  readonly healthy: number;
  readonly words: string;
}

export interface SpaceConnection {
  readonly tone: Tone;
  /** Says the state in words, for the row's tooltip: `Reconnecting: The cluster refused the connection · connect.refused`. */
  readonly label: string;
  /**
   * What is wrong in a word or two, while something is, which the active
   * space's mode gives way to: `reconnecting`.
   */
  readonly trouble?: string;
  /** The version of what the space reaches, once known: `v1.33.4`. */
  readonly version?: string;
  /** Of a space that was not reached only what its count waits for besides: one from before is old, but while the connection is tried again it stands. */
  readonly failing?: SpaceCount;
  /** Known only while the side bar shows, of the active space while it is reached. */
  readonly health?: SpaceHealth;
  /** What the connection to the cluster failed with, while it does. */
  readonly failure?: ErrorLike;
  /** When the connection was first lost, while it is. */
  readonly lostAt?: number;
  /** When what was read of the cluster stopped being newer, while it has. */
  readonly since?: number;
}

/** What a feature knows about a space's connection, for its row in the side bar. */
export interface SpaceStatusProvider {
  readonly changes: Changes;
  status(space: string): SpaceConnection | undefined;
}

/**
 * The connection of each space as features report it (ARCHITECTURE 4.2):
 * the workbench draws it in the side bar without knowing what connects.
 */
export class SpaceStatus {
  readonly changes = new Changes();
  readonly #providers = new Set<SpaceStatusProvider>();
  /** The lines on screen over views of the active cluster, each with what it says. */
  readonly #lines = new Map<object, string>();

  /** What a line on screen says of the active cluster, while one does (ARCHITECTURE 4.1). */
  get line(): string | undefined {
    return this.#lines.values().next().value;
  }

  /** A line that says `title` came on screen; what it returns takes it off. */
  lineShown(title: string): () => void {
    const line = {};
    this.#lines.set(line, title);
    this.changes.emit();
    return () => {
      this.#lines.delete(line);
      this.changes.emit();
    };
  }

  register(provider: SpaceStatusProvider): () => void {
    this.#providers.add(provider);
    const unsubscribe = provider.changes.subscribe(() => {
      this.changes.emit();
    });
    this.changes.emit();
    return () => {
      unsubscribe();
      this.#providers.delete(provider);
      this.changes.emit();
    };
  }

  get(space: string): SpaceConnection | undefined {
    for (const provider of this.#providers) {
      const state = provider.status(space);
      if (state) return state;
    }
    return undefined;
  }
}
