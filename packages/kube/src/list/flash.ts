import type { Column, Gvr, ListSnapshot, RowId } from "@twigo/protocol";
import { columnRule } from "../columns";
import { changesPods, PODS_COLUMN } from "./drawn";
import { groupItemId } from "./items";

/** Above this many changed rows in one batch nothing flashes: a rollout would strobe the table. */
export const FLASH_ROW_LIMIT = 8;
const FLASH_MS = 1000;

/**
 * Remembers when each cell last changed, so a flash survives the batches that
 * follow it within its second (ARCHITECTURE 4.4). A row's flashes are one
 * map, kept as it is until one of them starts or ends, so that a grid draws
 * again the rows whose map changed and no other.
 */
export class FlashTracker {
  readonly #changed = new Map<RowId, ReadonlyMap<string, number>>();
  #seq = 0;
  #columns: readonly Column[] | undefined;
  #still: ReadonlySet<number> = new Set();
  #rowPods: ReadonlySet<number> = new Set();
  #workloadPods: ReadonlySet<number> = new Set();

  constructor(private readonly gvr: Gvr) {}

  /**
   * A column whose rule does not flash, such as a measure that moves at
   * every poll, neither flashes nor counts toward the limit of rows. With
   * `flashes` off, which is the `list.flash` setting, the batch starts no
   * flash and those on their way end as they would.
   */
  record(snapshot: ListSnapshot, now: number, flashes = true): void {
    if (snapshot.seq === this.#seq) return;
    this.#seq = snapshot.seq;
    for (const [id, columns] of this.#changed) {
      const alive = [...columns].filter(([, at]) => now - at < FLASH_MS);
      if (alive.length === columns.size) continue;
      if (alive.length === 0) this.#changed.delete(id);
      else this.#changed.set(id, new Map(alive));
    }
    if (!flashes) return;
    const flashing = [
      ...[...snapshot.changed].map(
        ([id, cells]) => [id, this.#flashing(snapshot, cells, false)] as const,
      ),
      ...[...snapshot.changedGroups].map(
        ([group, cells]) =>
          [groupItemId(group), this.#flashing(snapshot, cells, true)] as const,
      ),
    ].filter(([, names]) => names.length > 0);
    if (flashing.length > FLASH_ROW_LIMIT) return;
    for (const [id, names] of flashing) {
      const next = new Map(this.#changed.get(id));
      for (const name of names) next.set(name, now);
      this.#changed.set(id, next);
    }
  }

  #flashing(
    { columns }: ListSnapshot,
    cells: readonly number[],
    workload: boolean,
  ): string[] {
    if (columns !== this.#columns) {
      this.#columns = columns;
      const where = (holds: (column: Column) => boolean) =>
        new Set(columns.flatMap((column, at) => (holds(column) ? [at] : [])));
      this.#still = where((column) => !columnRule(this.gvr, column).flash);
      this.#rowPods = where(({ name }) => changesPods(this.gvr, name, false));
      this.#workloadPods = where(({ name }) =>
        changesPods(this.gvr, name, true),
      );
    }
    const pods = workload ? this.#workloadPods : this.#rowPods;
    return cells.flatMap((cell) => {
      const column = columns[cell];
      if (!column || this.#still.has(cell)) return [];
      return pods.has(cell) ? [column.name, PODS_COLUMN] : [column.name];
    });
  }

  /** When each of a row's flashes started, by column name; none for a row with none. */
  of(id: RowId): ReadonlyMap<string, number> | undefined {
    return this.#changed.get(id);
  }
}
