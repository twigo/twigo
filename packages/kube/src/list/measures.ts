import type { Column, Gvr } from "@twigo/protocol";
import { Changes } from "@twigo/workbench";
import { columnRule, startHidden, WORKLOAD_COLUMN } from "../columns";
import { groupedBy, type ListPreset } from "../presets";
import { drawnAsPods, PODS_COLUMN } from "./drawn";

const NONE: ReadonlySet<string> = new Set();

/**
 * Which columns of each kind are measures, by the space and the kind's
 * group and resource, as the lists of the session learnt it from their
 * columns: one space's cluster may serve the Metrics API and another's not.
 * A batch whose columns say `cpu` or `memory` adds to it and none takes from
 * it: a list's first batches may not know the columns yet, and a list
 * opened again for the kind leaves its measures out of its query at once.
 * A kind whose columns came, with no measure among them, is known to have
 * none in that space.
 */
export class KnownMeasures {
  readonly changes = new Changes();
  readonly #known = new Map<string, ReadonlySet<string>>();

  get(space: string, gvr: Gvr): ReadonlySet<string> {
    return this.#known.get(key(space, gvr)) ?? NONE;
  }

  /** Whether the columns of a list of the kind in the space came, which says its measures, if it has any. */
  knows(space: string, gvr: Gvr): boolean {
    return this.#known.has(key(space, gvr));
  }

  learn(space: string, gvr: Gvr, columns: readonly Column[]): void {
    if (columns.length === 0) return;
    const known = this.get(space, gvr);
    const names = columns
      .filter((column) => columnRule(gvr, column).metric)
      .map((column) => column.name);
    if (this.knows(space, gvr) && names.every((name) => known.has(name))) {
      return;
    }
    this.#known.set(key(space, gvr), new Set([...known, ...names]));
    this.changes.emit();
  }
}

function key(space: string, { group, resource }: Gvr): string {
  return `${space}\n${group}/${resource}`;
}

/**
 * The column choices a query carries, which its text filter reads: the
 * person's over the columns the kind starts without, none without a text,
 * since they then change no rows, and none of a measure's column, which the
 * filter never reads. A choice of Pods is one of the columns it stands for.
 */
export function readColumns(
  gvr: Gvr,
  preset: ListPreset,
  measured: ReadonlySet<string>,
  text: string,
): Record<string, boolean> | null {
  const { columns } = preset;
  const pods = drawnAsPods(gvr, groupedBy(gvr, preset) === WORKLOAD_COLUMN);
  const choices = Object.entries({
    ...Object.fromEntries(startHidden(gvr).map((name) => [name, false])),
    ...columns,
    ...Object.fromEntries(
      pods.map((name) => [name, columns[PODS_COLUMN] ?? true]),
    ),
  }).filter(
    ([name, shown]) =>
      !measured.has(name) &&
      !(name === PODS_COLUMN && pods.length > 0) &&
      !(shown && pods.includes(name)),
  );
  return text !== "" && choices.length > 0 ? Object.fromEntries(choices) : null;
}
