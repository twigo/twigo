export type GrantColumn =
  "Context" | "Namespaces" | "Logs" | "Last used" | "State" | "Actions";

export interface Column {
  readonly name: GrantColumn;
  /** In px: what the column takes, or the least it takes while it grows with the room. */
  readonly width: number;
  readonly grows?: boolean;
}

/** Between two columns, in px, as the `pr-3` of a table's cells draws it. */
const GAP = 12;

const COLUMNS: readonly Column[] = [
  { name: "Context", width: 96, grows: true },
  { name: "Namespaces", width: 120, grows: true },
  { name: "Logs", width: 44 },
  { name: "Last used", width: 104 },
  { name: "State", width: 152 },
  { name: "Actions", width: 192 },
];

/** The order the columns leave a narrowing page, the first to go first. Context and Actions stay. */
const LEAVING: readonly GrantColumn[] = [
  "Last used",
  "Logs",
  "State",
  "Namespaces",
];

function taken(columns: readonly Column[]): number {
  return (
    columns.reduce((sum, { width }) => sum + width, 0) +
    GAP * (columns.length - 1)
  );
}

/** The room the page's columns take at their narrowest, when only those that stay are left. */
export const LEAST_ROOM = taken(
  COLUMNS.filter(({ name }) => !LEAVING.includes(name)),
);

/**
 * The columns every card draws in `room` px: all of them, or what is left when
 * the first to leave have gone, one at a time, until the rest fit. The same
 * room gives the same columns, whichever way it came.
 */
export function columnsIn(room: number): readonly Column[] {
  let shown = COLUMNS;
  for (const leaving of LEAVING) {
    if (taken(shown) <= room) break;
    shown = shown.filter(({ name }) => name !== leaving);
  }
  return shown;
}

/** `grid-template-columns` for a table of `columns`: the same for every card, so a column stands at one x in all of them. Each column but the last holds the gap its cell leaves on its right. */
export function template(columns: readonly Column[]): string {
  return columns
    .map(({ width, grows }, index) => {
      const track = width + (index < columns.length - 1 ? GAP : 0);
      return grows ? `minmax(${String(track)}px, 1fr)` : `${String(track)}px`;
    })
    .join(" ");
}
