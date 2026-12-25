import type { ServedMetrics, Sort } from "@twigo/protocol";
import { leaving, type GridColumn } from "@twigo/ui";
import type { ColumnRule } from "../columns";
import type { ShownColumn } from "./cells";
import { metricsNote } from "./metrics";

interface Candidate {
  readonly name: string;
  readonly rule: ColumnRule;
}

/**
 * The columns a list shows in `room` px, in their order, each with the one
 * that left into it, and the names of those that left. A primary column never
 * leaves; the rest go by `leaving`.
 */
function fitColumns<C extends Candidate>(
  chosen: readonly C[],
  widthOf: (column: C) => number,
  room: number,
): {
  columns: readonly (C & { readonly merged?: C })[];
  gone: ReadonlySet<string>;
} {
  const gone = leaving(
    chosen
      .filter((column) => column.rule.primary)
      .reduce((sum, column) => sum + widthOf(column), 0),
    chosen
      .filter((column) => !column.rule.primary)
      .map((column) => ({
        name: column.name,
        width: widthOf(column),
        drop: column.rule.drop,
        ...(column.rule.into && { into: column.rule.into }),
      })),
    room,
  );
  const columns = chosen
    .filter((column) => !gone.has(column.name))
    .map((column) => {
      const merged = chosen.find(
        (other) =>
          gone.has(other.name) && other.rule.into?.column === column.name,
      );
      return merged ? { ...column, merged } : column;
    });
  return { columns, gone };
}

/** What a list says when it is sorted by a column that has no room at its width. */
function lostSort(
  sort: Sort | null | undefined,
  gone: ReadonlySet<string>,
): string | undefined {
  return sort && gone.has(sort.column)
    ? `Sorted by ${sort.column}, ${sort.descending ? "descending" : "ascending"}: the column has no room at this width.`
    : undefined;
}

/**
 * What a grid of `chosen` columns draws in `room` px: the columns it shows,
 * by name, the room the ones that left leave in the ones they went into, the
 * widths those made wider than the person's, and its `GridColumn`s, parallel
 * to the shown ones.
 */
export function fitGrid<C extends ShownColumn>({
  chosen,
  widths,
  room,
  metrics,
  sort,
}: {
  chosen: readonly C[];
  widths: Readonly<Record<string, number>>;
  room: number;
  metrics: ServedMetrics | null;
  sort: Sort | null | undefined;
}) {
  const widthOf = (column: Candidate) =>
    widths[column.name] ?? column.rule.width;
  const wide = fitColumns(chosen, widthOf, room);
  // Pods gives up its shares before it leaves.
  const { columns, gone } = chosen.some(
    (column) => column.pods && wide.gone.has(column.name),
  )
    ? fitColumns(
        chosen.map((column) =>
          column.pods
            ? {
                ...column,
                rule: { ...column.rule, width: column.pods.narrow },
                pods: { ...column.pods, bare: true as const },
              }
            : column,
        ),
        widthOf,
        room,
      )
    : wide;
  const byName = new Map(columns.map((column) => [column.name, column]));
  const mergedRoom = (name: string) =>
    byName.get(name)?.merged?.rule.into?.room ?? 0;
  const widened = Object.fromEntries(
    columns
      .filter((column) => column.merged && widths[column.name] !== undefined)
      .map((column) => [
        column.name,
        widthOf(column) + mergedRoom(column.name),
      ]),
  );
  const sortLost = lostSort(sort, gone);
  const gridColumns: readonly GridColumn[] = columns.map((column) => {
    const note =
      metricsNote(metrics, column) ??
      (column.rule.primary ? sortLost : undefined);
    return {
      id: column.name,
      title: column.rule.title ?? column.name,
      width: widthOf(column) + mergedRoom(column.name),
      fill: column.rule.grow,
      ...(column.rule.wraps && { wraps: true }),
      align: column.rule.align,
      numeric: column.rule.figures,
      descendFirst: column.rule.descendFirst,
      ...(note !== undefined && { note }),
    };
  });
  return { columns, byName, mergedRoom, widened, gridColumns };
}
