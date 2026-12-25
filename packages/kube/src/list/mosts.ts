import { useLayoutEffect, useMemo, useState, type RefObject } from "react";
import type { Row, RowGroup } from "@twigo/protocol";
import { columnWidth, emWidth, fontOf, type Font } from "@twigo/ui";
import type { ShownColumn } from "./cells";

/** The least of the most a name's column grows to. */
const NAME_LEAST = 200;
const MOST = 340;
/** The page sets a text up to half a px wider than a canvas measures it. */
const SPARE = 1;

/** Where the font of the names and that of the other texts is read. */
const DRAWN = { name: "[data-name]", text: "[data-fit]" } as const;
type Face = keyof typeof DRAWN;
type Fonts = Readonly<Partial<Record<Face, Font>>>;

interface Asking {
  readonly column: string;
  readonly face: Face;
  readonly texts: ReadonlySet<string>;
  /** The px drawn before each text. */
  readonly before: number;
}

interface Drawn {
  readonly columns: readonly ShownColumn[];
  readonly rows: ReadonlyMap<string, Row>;
  readonly groups: ReadonlyMap<string, RowGroup>;
  /** Rows stand under their parents, the workloads of `groups`. */
  readonly tree: boolean;
  /** The px drawn before a name. */
  readonly lead: number;
}

/**
 * What a column of names or of plain texts draws, none for another: in a tree, a row under its
 * parent is named by what tells it from its siblings; an event by its object.
 */
function asking(
  { name, index, rule, pods }: ShownColumn,
  { rows, groups, tree, lead }: Drawn,
): Asking | undefined {
  const named = rule.primary === true;
  const text =
    rule.cell === "text" && !pods && !rule.grow && rule.align === "start";
  if (!named && !text) return undefined;
  const texts = new Set<string>();
  const add = (row: Row, generated: number | null) => {
    const cell = String(row.cells[index] ?? "");
    if (rule.cell === "object") texts.add(cell.slice(cell.indexOf("/") + 1));
    // Some are drawn in tabular numerals, each as wide as a 0.
    else if (!named) texts.add(cell.replace(/\d/g, "0"));
    else texts.add(generated === null ? cell : cell.slice(generated));
  };
  for (const row of rows.values()) add(row, tree ? row.generated : null);
  if (tree)
    for (const { workload } of groups.values())
      if (workload) add(workload.row, null);
  return {
    column: name,
    face: named ? "name" : "text",
    texts,
    before: named ? lead : 0,
  };
}

/**
 * The widest the columns of names and of plain texts grow to: what the texts seen ask. They shrink
 * only as `key`, the rows the list asks for, changes. Texts are measured in the font of the first
 * drawn in `boxRef`.
 */
export function useMosts(
  boxRef: RefObject<HTMLElement | null>,
  key: string,
  { columns, rows, groups, tree, lead }: Drawn,
): Readonly<Record<string, number>> {
  const [fonts, setFonts] = useState<Fonts>({});
  useLayoutEffect(() => {
    const read = (face: Face) => {
      const drawn = boxRef.current?.querySelector(DRAWN[face]);
      return (drawn && fontOf(drawn)) ?? fonts[face];
    };
    const [name, text] = [read("name"), read("text")];
    if (name !== fonts.name || text !== fonts.text)
      setFonts({ ...(name && { name }), ...(text && { text }) });
  }, [boxRef, rows, groups, fonts]);
  const asked = useMemo(
    () =>
      columns.flatMap((column) => {
        const asks = asking(column, { columns, rows, groups, tree, lead });
        const font = asks && fonts[asks.face];
        if (!font) return [];
        let widest = 0;
        for (const text of asks.texts)
          widest = Math.max(widest, emWidth(text, font) * font.size);
        const named = asks.face === "name";
        const width = columnWidth(asks.before + widest + SPARE, named && tree);
        const least = named ? NAME_LEAST : column.rule.width;
        const most = Math.min(Math.max(width, least), MOST);
        return most > column.rule.width ? [{ column: column.name, most }] : [];
      }),
    [columns, rows, groups, tree, lead, fonts],
  );
  const [seen, setSeen] = useState<{
    readonly key: string;
    readonly mosts: Readonly<Record<string, number>>;
  }>({ key, mosts: {} });
  const held = seen.key === key ? seen.mosts : {};
  const wider = asked.filter(({ column, most }) => most > (held[column] ?? 0));
  if (seen.key === key && wider.length === 0) return held;
  const mosts = {
    ...held,
    ...Object.fromEntries(wider.map(({ column, most }) => [column, most])),
  };
  setSeen({ key, mosts });
  return mosts;
}
