import { useLayoutEffect, useMemo, useState, type RefObject } from "react";
import type { Row, RowGroup } from "@twigo/protocol";
import { columnWidth, emWidth, fontOf, type Font } from "@twigo/ui";
import type { ShownColumn } from "./cells";

/** How far the name column grows: as the names ask, between these. */
const LEAST = 200;
const MOST = 340;

/**
 * The names the column draws: in a tree, a row under its parent by what tells
 * it from its siblings, and the parent by its own; an event's by its object.
 */
export function namesOf(
  { index, rule }: ShownColumn,
  {
    rows,
    groups,
    tree,
  }: { rows: Iterable<Row>; groups: Iterable<RowGroup>; tree: boolean },
): string[] {
  const names = Array.from(rows, ({ cells, generated }) => {
    const text = String(cells[index] ?? "");
    if (rule.cell === "object") return text.slice(text.indexOf("/") + 1);
    return tree && generated !== null ? text.slice(generated) : text;
  });
  for (const { workload } of groups)
    if (workload) names.push(String(workload.row.cells[index] ?? ""));
  return names;
}

/**
 * The widest the name column of a list grows to: what the names seen ask,
 * `before` the px drawn before each. It shrinks only as `key`, the rows the
 * list asks for, changes. Names are measured in the font of the first one
 * drawn in `boxRef`.
 */
export function useNameMost(
  boxRef: RefObject<HTMLElement | null>,
  names: readonly string[],
  key: string,
  { before, tree }: { before: number; tree: boolean },
): number {
  const [font, setFont] = useState<Font>();
  useLayoutEffect(() => {
    const drawn = boxRef.current?.querySelector("[data-name]");
    const read = drawn && fontOf(drawn);
    if (read && read !== font) setFont(read);
  }, [boxRef, names, font]);
  const width = useMemo(
    () =>
      font
        ? names.reduce(
            (widest, name) => Math.max(widest, emWidth(name, font) * font.size),
            0,
          )
        : 0,
    [names, font],
  );
  const [seen, setSeen] = useState({ key, width });
  if (seen.key !== key || seen.width < width) setSeen({ key, width });
  const asked = columnWidth(before + seen.width, tree);
  return Math.min(Math.max(asked, LEAST), MOST);
}
