import type { Column, Row } from "@twigo/protocol";
import { rowFinished, rowTone } from "../columns";
import type { ShownColumn } from "./cells";

/**
 * Whether a status word drawn in the row is toned, which then says why the row
 * fails or waits, so a short ratio beside it stays plain.
 */
function statusToned(row: Row, columns: readonly ShownColumn[]): boolean {
  return columns.some((column) => {
    const cell = row.cells[column.index];
    return (
      column.rule.cell === "status" &&
      typeof cell === "string" &&
      column.rule.tone?.(cell) !== undefined
    );
  });
}

export interface RowDecision {
  readonly tone: ReturnType<typeof rowTone>;
  readonly finished: boolean;
  readonly statusToned: boolean;
}

/**
 * A row's tone, whether it finished and whether its status is toned, decided
 * once for its item and all its cells. It remembers each row against the
 * columns it was made for, and forgets it with the row, so a grid makes one for
 * its columns and keeps it while they stand.
 */
export function decideRows(
  columns: readonly Column[],
  shown: readonly ShownColumn[],
): (row: Row) => RowDecision {
  const decided = new WeakMap<Row, RowDecision>();
  return (row) => {
    let decision = decided.get(row);
    if (!decision) {
      decision = {
        tone: rowTone(columns, row),
        finished: rowFinished(columns, row),
        statusToned: statusToned(row, shown),
      };
      decided.set(row, decision);
    }
    return decision;
  };
}
