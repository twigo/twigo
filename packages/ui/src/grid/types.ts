import type { Tone } from "../lib/tone";

export interface GridColumn {
  readonly id: string;
  readonly title: string;
  /** The least width in px, and the starting one, until the user drags or fits it. */
  readonly width: number;
  /** What a double click on its edge leaves it at the least, whatever its cells show. */
  readonly fits?: number;
  /**
   * The widest it grows to from `width` while the grid has the room: what its
   * content asks, which its owner works out. What no column takes stays free at
   * the rows' end.
   */
  readonly most?: number;
  /** Takes what is left while the user has not sized it: a message. */
  readonly fill?: boolean;
  /** A lined row's cell of it takes the second line too and wraps over both, in place of the grid's `line`. */
  readonly wraps?: boolean;
  /**
   * A first column's: the px its cell draws before its text, such as an icon,
   * which a child's indent and a second line start after.
   */
  readonly lead?: number;
  readonly align?: "start" | "end";
  /** Its cells are figures, which line up in tabular numerals. */
  readonly numeric?: boolean;
  /** A first click on its header sorts it descending, and the second ascending. */
  readonly descendFirst?: boolean;
  /** `false` where no click on its header sorts by it. */
  readonly sorts?: boolean;
  /** A quiet mark beside the title, whose tooltip says this. */
  readonly note?: string;
  /** A hovered row's icons may lie over its cells, as over an age or a measure, when it is among the last columns. */
  readonly coverable?: boolean;
}

/** When each cell of a row last changed, by column id. */
export type RowFlash = ReadonlyMap<string, number>;

export interface GridSort {
  readonly column: string;
  readonly descending: boolean;
}

/**
 * An item of the grid's sequence: a row, the header of a group of rows, or a
 * caption over the rows that follow it, which nothing selects.
 */
export type GridItem<R, G> =
  | {
      readonly type: "row";
      readonly id: string;
      readonly data: R;
      /** An abnormal row is drawn as a band in its tone. */
      readonly tone?: Tone;
      /** It has children, and whether they show; without it, it has none. */
      readonly open?: boolean;
      /** A child of the parent row before it. */
      readonly child?: true;
      /** It has a second line, which the grid's `line` fills and its height counts. */
      readonly lined?: boolean;
      /** Without a menu where false, as a row that stands for nothing to act on. */
      readonly menu?: boolean;
    }
  | {
      readonly type: "group";
      readonly id: string;
      readonly data: G;
      readonly open: boolean;
    }
  | {
      readonly type: "caption";
      readonly id: string;
      readonly text: string;
    };
