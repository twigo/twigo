import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { ListController } from "../lib/list";

export interface TreeRow {
  readonly id: string;
  /** The row it stands under. */
  readonly parent?: string | undefined;
  /** Whether what stands under it shows, for a row that folds. */
  readonly open?: boolean | undefined;
}

const idsOf = (rows: readonly TreeRow[]) => rows.map(({ id }) => id);

/** The row the person left the cursor at, among the rows as they stood while it was one of them. */
interface Cursor {
  readonly id: string;
  readonly among: readonly string[];
}

/** Where the cursor is: at its row, or, while that is gone, at the one in its place, the next that stood after it or else the last before. */
function cursorAt(rows: readonly TreeRow[], { id, among }: Cursor): number {
  const shown = idsOf(rows);
  const was = among.indexOf(id);
  const nearest = [...among.slice(was), ...among.slice(0, was).reverse()];
  const near = nearest.find((each) => shown.includes(each));
  return near === undefined ? 0 : shown.indexOf(near);
}

export function scrollToRow(id: string) {
  document.getElementById(id)?.scrollIntoView({ block: "nearest" });
}

/**
 * The cursor of a tree whose owner flattens what is open into rows: the tree
 * is one tab stop, and the list commands move through it while it has the
 * focus. Left folds a row or goes to the one it stands under, Right opens it
 * or goes to the first under it.
 */
export function useTreeCursor<Row extends TreeRow>({
  rows,
  start,
  onActivate,
  onToggle,
  register,
}: {
  rows: readonly Row[];
  /** Where the cursor is until the person moves it. */
  start: number;
  onActivate: (row: Row) => void;
  onToggle: (id: string) => void;
  register:
    | ((element: HTMLElement, controller: ListController) => () => void)
    | undefined;
}) {
  const ids = useId();
  const [element, setElement] = useState<HTMLElement | null>(null);
  const [cursor, setCursor] = useState<Cursor>();
  const at = cursor ? cursorAt(rows, cursor) : Math.max(start, 0);
  const current = rows[at];
  if (cursor && current?.id === cursor.id) {
    const among = idsOf(rows);
    if (among.join() !== cursor.among.join())
      setCursor({ id: cursor.id, among });
  }
  const rowId = (index: number) => `${ids}-${String(index)}`;

  const moveTo = (index: number) => {
    const row = rows[index];
    if (!row) return;
    setCursor({ id: row.id, among: idsOf(rows) });
    scrollToRow(rowId(index));
  };
  const latest = useRef({ rows, at, moveTo, onActivate, onToggle });
  useEffect(() => {
    latest.current = { rows, at, moveTo, onActivate, onToggle };
  });
  const controller = useMemo<ListController>(() => {
    // The cursor's row, which it stays at though the one it stands for comes
    // back, since the person acts on it.
    const row = () => {
      const { rows: shown, at: index } = latest.current;
      latest.current.moveTo(index);
      return shown[index];
    };
    return {
      move(delta) {
        const { rows: shown, at: index } = latest.current;
        latest.current.moveTo(
          Math.min(Math.max(index + delta, 0), shown.length - 1),
        );
      },
      moveToEdge(edge) {
        const { rows: shown } = latest.current;
        latest.current.moveTo(edge === "first" ? 0 : shown.length - 1);
      },
      activate() {
        const target = row();
        if (target) latest.current.onActivate(target);
      },
      collapse() {
        const target = row();
        if (!target) return;
        if (target.open) latest.current.onToggle(target.id);
        else
          latest.current.moveTo(
            latest.current.rows.findIndex(({ id }) => id === target.parent),
          );
      },
      expand() {
        const target = row();
        if (!target) return;
        const { rows: shown, at: index } = latest.current;
        if (target.open === false) latest.current.onToggle(target.id);
        else if (shown[index + 1]?.parent === target.id)
          latest.current.moveTo(index + 1);
      },
    };
  }, []);

  useEffect(() => {
    if (!element || !register) return;
    return register(element, controller);
  }, [element, register, controller]);

  return {
    at,
    moveTo,
    rowId,
    /** What the element that holds the rows takes. */
    tree: {
      ref: setElement,
      role: "tree",
      tabIndex: 0,
      "aria-activedescendant": current ? rowId(at) : undefined,
    } as const,
  };
}
