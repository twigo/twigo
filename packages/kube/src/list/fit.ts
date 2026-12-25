import type { ServedMetrics, Sort } from "@twigo/protocol";
import { leaving, type GridColumn } from "@twigo/ui";
import { DROP, type ColumnRule } from "../columns";
import type { ShownColumn } from "./cells";
import { metricsNote } from "./metrics";

interface Candidate {
  readonly name: string;
  readonly rule: ColumnRule;
  readonly pods?: ShownColumn["pods"];
}

/** The least room the shares of twelve pods and the ratio beside them take, of a workload of a thousand. */
const SHARES_LEAST = 224;
/** The shares leave a list as a column does, and their column stays with the ratio. */
const SHARES = "Pods' shares";

/**
 * The columns a list shows in `room` px, in their order, each with its width
 * and with the one that left into it, and the names of those that left. A
 * primary column never leaves; the rest go by `leaving`.
 */
function fitColumns<C extends Candidate>(
  chosen: readonly C[],
  widthOf: (column: C) => number,
  room: number,
): {
  columns: readonly {
    readonly column: C;
    readonly merged?: C;
    readonly width: number;
    readonly bare: boolean;
  }[];
  gone: ReadonlySet<string>;
} {
  const shares = (column: C) =>
    column.pods && widthOf(column) >= SHARES_LEAST
      ? widthOf(column) - column.pods.narrow
      : 0;
  const gone = leaving(
    chosen
      .filter((column) => column.rule.primary)
      .reduce((sum, column) => sum + widthOf(column), 0),
    chosen
      .filter((column) => !column.rule.primary)
      .flatMap((column) => [
        {
          name: column.name,
          width: widthOf(column) - shares(column),
          drop: column.rule.drop,
          ...(column.rule.into && { into: column.rule.into }),
        },
        ...(shares(column) > 0
          ? [{ name: SHARES, width: shares(column), drop: DROP.shares }]
          : []),
      ]),
    room,
  );
  const columns = chosen
    .filter((column) => !gone.has(column.name))
    .map((column) => {
      const merged = chosen.find(
        (other) =>
          gone.has(other.name) && other.rule.into?.column === column.name,
      );
      const left = gone.has(SHARES) ? shares(column) : 0;
      return {
        column,
        ...(merged && { merged }),
        width: widthOf(column) - left,
        bare: column.pods !== undefined && (left > 0 || shares(column) === 0),
      };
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
 * widths in effect of those the person sized, and its `GridColumn`s, parallel
 * to the shown ones.
 */
export function fitGrid<C extends ShownColumn>({
  chosen,
  widths: sized,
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
  const { columns: fitted, gone } = fitColumns(
    chosen,
    (column) => sized[column.name] ?? column.rule.width,
    room,
  );
  const columns = fitted.map(({ column, merged, bare }) => ({
    ...column,
    ...(merged && { merged }),
    ...(column.pods && bare && { pods: { ...column.pods, bare } }),
  }));
  const byName = new Map(columns.map((column) => [column.name, column]));
  const mergedRoom = (name: string) =>
    byName.get(name)?.merged?.rule.into?.room ?? 0;
  const drawn = new Map(
    fitted.map(({ column: { name }, width }) => [
      name,
      width + mergedRoom(name),
    ]),
  );
  const widths = Object.fromEntries(
    [...drawn].filter(([name]) => sized[name] !== undefined),
  );
  const sortLost = lostSort(sort, gone);
  const gridColumns: readonly GridColumn[] = columns.map((column) => {
    const note =
      metricsNote(metrics, column) ??
      (column.rule.primary ? sortLost : undefined);
    return {
      id: column.name,
      title: column.rule.title ?? column.name,
      width: drawn.get(column.name) ?? column.rule.width,
      fill: column.rule.grow,
      ...(column.rule.wraps && { wraps: true }),
      align: column.rule.align,
      numeric: column.rule.figures,
      descendFirst: column.rule.descendFirst,
      ...(note !== undefined && { note }),
    };
  });
  return { columns, byName, mergedRoom, widths, gridColumns };
}
