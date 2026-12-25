import {
  createContext,
  memo,
  useContext,
  useCallback,
  useEffect,
  useEffectEvent,
  useId,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
  type SyntheticEvent,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ChevronDown, ChevronRight, Ellipsis } from "lucide-react";
import { cn } from "../lib/cn";
import type { ListController } from "../lib/list";
import type { Tone } from "../lib/tone";
import { useWidth } from "../lib/useWidth";
import {
  ActionContextMenu,
  ActionDropdown,
  InlineActions,
  type Action,
  type ActionGroups,
} from "../components/actions";
import { EmptyState } from "../components/empty-state";
import { Skeleton } from "../components/skeleton";
import { CHEVRON_WIDTH, fitWidth } from "./fit";
import { HeaderCell, MarkBox } from "./header";
import { LINE_HEIGHT, ROW_HEIGHT, useSizes, type GridRun } from "./runs";
import type { GridColumn, GridItem, GridSort, RowFlash } from "./types";

const HEADER_HEIGHT = 28;
const CELL_PADDING = 8;
/** What a chevron takes before a cell's content: its 20 px button, 4 of them in the padding, and 6 px after it. */
const MARK_WIDTH = 28;
export const ACTIONS_WIDTH = 32;
/** What a grid with marks takes beside its columns. */
export const GUTTERS_WIDTH = MARK_WIDTH + ACTIONS_WIDTH;
/**
 * A row's first cells stay while the grid scrolls sideways: they cover what
 * passes under them, and their own tint, which `before` carries, lies over
 * their fill as the row's does over the grid's. The row's overlays, which
 * sit at `z-[2]`, lie over them.
 */
const HELD =
  "sticky z-[1] isolate bg-editor before:pointer-events-none before:absolute before:inset-0 before:-z-10";
/** A held cell of a row is as tall as its line, so that its edge and its fill are too. */
const HELD_CELL = `${HELD} self-stretch content-center`;
/**
 * A problem row's edge and band, which its tone sets through `--edge` and
 * `--band` (index.css). The pointer's hover lies over the band; the cursor and
 * marks take its place, since laid over it they leave text in the tone below
 * 4.5:1 in both themes, and text in support in the light one.
 */
const EDGE = "shadow-[inset_3px_0_0_var(--edge)]";
const BAND = "bg-(--band) hover:bg-(image:--row-hover-layer)";
const BAND_HELD =
  "before:bg-(--band) group-hover/row:before:bg-(image:--row-hover-layer)";
const BAND_ENDS = "bg-(--band) bg-(image:--row-hover-layer)";
const MARK_CELL = "flex items-center justify-center";
const MARK_CELL_REVEALING = `${MARK_CELL} [&>button]:opacity-0 group-hover/row:[&>button]:opacity-100 focus-within:[&>button]:opacity-100`;
const MARK_HEADER_HELD = `${MARK_CELL} sticky left-0 z-20 bg-inherit`;
/** How long the pointer rests on a row before its icons show, so that a pass over the rows shows none. */
const HOVER_MS = 60;

/** How far the icons reach into the actions column: they end 2 px before the ⋯ button, which sits 4 px inside it. */
const ICONS_REACH = 2;

/** The width of `count` icons over a row's columns: 24 px each, 2 px apart, after 8 px, less what reaches into the actions column. */
const iconsWidth = (count: number) =>
  8 + count * 24 + (count - 1) * 2 - ICONS_REACH;

interface GridProps<R, G> {
  readonly label: string;
  readonly columns: readonly GridColumn[];
  /** Widths the user dragged or fitted, by column id. */
  readonly widths?: Readonly<Record<string, number>>;
  /** Without it the columns have no edges to drag. */
  readonly onResize?: (column: string, width: number) => void;
  readonly sort?: GridSort | null;
  /**
   * The items of the sequence in order, as runs of items of one height: a row
   * or a group's header is `ROW_HEIGHT`, a parent `PARENT_ROW_HEIGHT`, a
   * caption `CAPTION_HEIGHT`, and a second line adds `LINE_HEIGHT`.
   */
  readonly runs: readonly GridRun[];
  /**
   * What the items come from, such as the owner's query as one string: a
   * new value drops a keyboard move still waiting for its item, whose
   * index belongs to the items before.
   */
  readonly query: string;
  /** The item at an index, or undefined while it is not loaded. */
  readonly item: (index: number) => GridItem<R, G> | undefined;
  /** Where a loaded item sits, or -1. */
  readonly indexOf: (id: string) => number;
  /** The items on screen, start inclusive, end exclusive; stable identity. */
  readonly onRange: (start: number, end: number) => void;
  /**
   * A cell's content. A row draws again when what it shows changes, its
   * data, flash, mark, cursor, `columns`, `cell` or the grid's template, and
   * a scroll that keeps it in the window moves it as it is. An owner with
   * many rows keeps `columns`, `cell` and the data of rows that did not
   * change the same between renders.
   */
  readonly cell: (row: R, column: GridColumn) => ReactNode;
  /**
   * The second line of a lined row: inline text, which the grid cuts at the
   * row's end. Kept the same between renders, as `cell` is.
   */
  readonly line?: (row: R) => ReactNode;
  readonly group?: (group: G) => ReactNode;
  /** Opens or closes a group or a parent row. */
  readonly onToggle?: (id: string) => void;
  /** Its rows are parents and their children. */
  readonly tree?: boolean;
  /** Free room after the last item, for what floats over the grid's foot. */
  readonly endRoom?: number;
  /** The selected row; the cursor follows it when it changes. */
  readonly selected: string | undefined;
  /** The row that the selected one is a child of, whether or not the selected one is loaded. */
  readonly selectedParent?: string | undefined;
  readonly onSelect: (id: string, row: R) => void;
  /** A click or Enter on a row. */
  readonly onActivate: (id: string, row: R) => void;
  /** Enter on a row, where it does something other than a click. */
  readonly onEnter?: (id: string, row: R) => void;
  /** A double click on a row, after the click that selected and activated it, and not on a control in it. */
  readonly onOpen?: (id: string, row: R) => void;
  /** Marked rows; without it the grid has no marks column. */
  readonly marked?: ReadonlySet<string>;
  readonly onMark?: (ids: readonly string[], marked: boolean) => void;
  /** The selected row's menu: a right click and its ⋯ select the row first. */
  readonly menu?: ActionGroups;
  /**
   * A row's first actions, as icons over the end of the row once the pointer
   * rests on it, run on that row; they show only where the free room at the
   * row's end and the columns there that may be covered have room for them,
   * and name no keys, which act on the selected row.
   */
  readonly inline?: (row: R) => readonly Action[];
  /**
   * A row's icons have come to show, after the pointer rested on it: the
   * time to ask what they need; what it returns runs once they go.
   */
  readonly onRest?: (row: R) => () => void;
  /** At the head of the actions column, such as the choice of columns. */
  readonly headerEnd?: ReactNode;
  /** Skeleton rows until the first rows come. */
  readonly loading: boolean;
  /** A line over the skeleton rows, to say why they last. */
  readonly waiting?: string | undefined;
  /** What shows when there are no items. */
  readonly empty?: ReactNode;
  /**
   * When the cells of a row last changed, to flash them; undefined for a row
   * with none. The same map until one of its flashes starts or ends, since a
   * row draws again only when it changes.
   */
  readonly flash?: (id: string) => RowFlash | undefined;
  /** Registers the focusable grid for the list commands while it is mounted. */
  readonly register?: (
    element: HTMLElement,
    controller: ListController,
  ) => () => void;
}

/** What a click on a column's title does. Without `onSort` the titles are no buttons. */
type Sorting =
  | {
      /**
       * The list has an order of its own: a third click on the sorted title,
       * after its first direction and the reverse, gives it back.
       */
      readonly ownOrder: true;
      readonly onSort?: (sort: GridSort | null) => void;
    }
  | {
      readonly ownOrder?: false;
      readonly onSort?: (sort: GridSort) => void;
    };

export type DataGridProps<R, G> = GridProps<R, G> & Sorting;

/** Whether a move passes `item` by: a caption takes no cursor, and a move to a child's parent passes its siblings. */
function passes<R, G>(item: GridItem<R, G>, toParent: boolean): boolean {
  return (
    item.type === "caption" ||
    (toParent && item.type === "row" && item.child === true)
  );
}

/** Where a move comes to from `from` by `step`: the first item that it does not pass or that has yet to load, or -1 past an end. */
function reach<R, G>(
  {
    item,
    length,
  }: {
    item: (index: number) => GridItem<R, G> | undefined;
    length: number;
  },
  from: number,
  step: 1 | -1,
  toParent: boolean,
): number {
  for (let at = from; at >= 0 && at < length; at += step) {
    const target = item(at);
    if (!target || !passes(target, toParent)) return at;
  }
  return -1;
}

function same(
  a: ReadonlySet<string> | undefined,
  b: ReadonlySet<string> | undefined,
): boolean {
  return (
    a === b || (a?.size === b?.size && [...(a ?? [])].every((id) => b?.has(id)))
  );
}

/**
 * A virtualized grid of rows (ARCHITECTURE 4.4), controlled and
 * domain-free: its owner says what each item is and how a cell reads, and
 * keeps the selection, the marks, the sort and the widths.
 */
export function DataGrid<R, G>(props: DataGridProps<R, G>) {
  const {
    label,
    columns,
    widths = {},
    onResize,
    sort = null,
    runs,
    query,
    item,
    indexOf,
    onRange,
    cell,
    line,
    group,
    onToggle,
    tree = false,
    endRoom = 0,
    selected,
    selectedParent,
    onSelect,
    onActivate,
    onEnter,
    onOpen,
    marked,
    onMark,
    menu = [],
    inline,
    onRest,
    headerEnd,
    loading,
    waiting,
    empty,
    flash,
    register,
  } = props;
  const ids = useId();
  const rowId = (index: number) => `${ids}-${String(index)}`;
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const shown = useWidth(element);
  const [cursor, setCursor] = useState(selected);
  const [followed, setFollowed] = useState(selected);
  if (selected !== followed) {
    setFollowed(selected);
    // A row that clears the selection as the cursor lands on it keeps the cursor.
    if (selected !== undefined || cursor === followed) setCursor(selected);
  }

  const sizes = useSizes(runs);
  const { length } = sizes;
  const virtualizer = useVirtualizer({
    count: loading ? 0 : length,
    getScrollElement: () => element,
    estimateSize: sizes.sizeAt,
    getItemKey: sizes.keyAt,
    overscan: 8,
    initialRect: { width: 0, height: 600 },
    // The header scrolls with the rows, ahead of them, and covers them once it sticks.
    scrollMargin: HEADER_HEIGHT,
    scrollPaddingStart: HEADER_HEIGHT,
    paddingEnd: endRoom,
    scrollPaddingEnd: endRoom,
  });
  const virtual = virtualizer.getVirtualItems();
  const first = virtual[0]?.index ?? 0;
  const last = virtual[virtual.length - 1]?.index ?? first;
  useEffect(() => {
    onRange(first, last + 1);
  }, [onRange, first, last]);

  const land = (target: GridItem<R, G>, marks?: readonly string[]) => {
    setCursor(target.id);
    if (target.type !== "row") {
      if (marks && marks.length > 0 && onMark) onMark(marks, true);
      return;
    }
    onSelect(target.id, target.data);
    if (marks && onMark) {
      // A parent takes no mark.
      const all =
        target.open !== undefined || marks.includes(target.id)
          ? marks
          : [...marks, target.id];
      if (all.length > 0) onMark(all, true);
    }
  };

  // A keyboard move can land outside the loaded window; the cursor lands
  // once the item arrives. A marking move keeps the cursor it left, which
  // is marked too if it is still a row of the list when the move lands;
  // its place is loaded by then, to tell. Until it lands the cursor shows
  // where it was; a press of the pointer in the grid, the grid's own keys
  // that act on the cursor, and a cursor, marks or query the owner changed
  // meanwhile drop the move.
  const [wanted, setWanted] = useState<{
    index: number;
    cursor: string | undefined;
    marked: ReadonlySet<string> | undefined;
    query: string;
    from?: { id: string; index: number };
    step: 1 | -1;
    toParent: boolean;
  }>();
  if (
    wanted !== undefined &&
    (wanted.index >= length ||
      wanted.cursor !== cursor ||
      !same(wanted.marked, marked) ||
      wanted.query !== query)
  )
    setWanted(undefined);
  const wantedItem = wanted === undefined ? undefined : item(wanted.index);
  const from = wanted?.from;
  const ready =
    wantedItem !== undefined &&
    (from === undefined ||
      from.index < 0 ||
      from.index >= length ||
      item(from.index) !== undefined);
  const latest = useRef({
    element,
    cursor,
    selectedParent,
    length,
    item,
    indexOf,
    onSelect,
    onActivate,
    onEnter,
    onOpen,
    onToggle,
    marked,
    query,
    onMark,
    land,
  });
  // Where the cursor was last seen, to move on from once it leaves the
  // window.
  const seen = useRef<{ id: string; index: number }>(undefined);
  const firstPress = useRef<string>(undefined);
  useEffect(() => {
    latest.current = {
      element,
      cursor,
      selectedParent,
      length,
      item,
      indexOf,
      onSelect,
      onActivate,
      onEnter,
      onOpen,
      onToggle,
      marked,
      query,
      onMark,
      land,
    };
    const at = cursor === undefined ? -1 : indexOf(cursor);
    if (cursor !== undefined && at >= 0)
      seen.current = { id: cursor, index: at };
  });
  // Scrolls to where a move comes, and to the caption over it where that is above.
  const show = useCallback(
    (index: number) => {
      const over =
        index > 0 && latest.current.item(index - 1)?.type === "caption"
          ? virtualizer.measurementsCache[index - 1]
          : undefined;
      virtualizer.scrollToIndex(
        over && over.start < (virtualizer.scrollOffset ?? 0) + HEADER_HEIGHT
          ? index - 1
          : index,
      );
    },
    [virtualizer],
  );
  useEffect(() => {
    if (!wanted || !wantedItem || !ready) return;
    const { from: left, step, toParent } = wanted;
    if (passes(wantedItem, toParent)) {
      const next = reach(latest.current, wanted.index + step, step, toParent);
      if (next >= 0) show(next);
      setWanted(next < 0 ? undefined : { ...wanted, index: next });
      return;
    }
    // The heights may have changed since the move began.
    show(wanted.index);
    if (left === undefined) {
      latest.current.land(wantedItem);
    } else {
      const { indexOf: find, item: at } = latest.current;
      const index = find(left.id);
      const origin = index < 0 ? undefined : at(index);
      latest.current.land(
        wantedItem,
        origin?.type === "row" && origin.open === undefined ? [left.id] : [],
      );
    }
    setWanted(undefined);
  }, [wanted, wantedItem, ready, show]);
  // The cursor's place, or where it was last seen once it left the window.
  const cursorAt = useCallback(() => {
    const { cursor: id, indexOf: find } = latest.current;
    if (id === undefined) return -1;
    const found = find(id);
    if (found >= 0) return found;
    const last = seen.current;
    return last?.id === id ? last.index : -1;
  }, []);

  // The height of the view that items show in, as last seen. A view that
  // shrinks keeps the cursor's row in sight if it was.
  const view = useRef<number>(undefined);
  const keepInSight = useEffectEvent(() => {
    // A grid with no height is not laid out, as in a tab that another covers.
    if (!element || element.clientHeight === 0) return;
    const height = element.clientHeight - endRoom;
    const before = view.current;
    view.current = height;
    if (before === undefined || height >= before) return;
    const row =
      cursor === undefined
        ? undefined
        : virtualizer.measurementsCache[indexOf(cursor)];
    if (!row) return;
    const top = element.scrollTop;
    if (row.start < top + before && row.end > top + height)
      virtualizer.scrollToOffset(
        Math.min(row.end - height, row.start - HEADER_HEIGHT),
      );
  });
  useEffect(() => {
    if (!element) return;
    const observer = new ResizeObserver(() => {
      keepInSight();
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
    };
  }, [element]);
  useEffect(() => {
    keepInSight();
  }, [element, endRoom]);

  // Rows act through these, which never change, so that the owner's new
  // handlers draw no row.
  const act = useMemo<RowActs<R>>(
    () => ({
      select(id, data) {
        setWanted(undefined);
        setCursor(id);
        latest.current.onSelect(id, data);
      },
      activate(id, data) {
        latest.current.onActivate(id, data);
      },
      open(id, data) {
        latest.current.onOpen?.(id, data);
      },
      mark(ids, on) {
        latest.current.onMark?.(ids, on);
      },
      toggle(id) {
        setWanted(undefined);
        const { element: grid, onToggle: toggle } = latest.current;
        // As its children go, the selected row among them.
        const parent =
          latest.current.selectedParent === id
            ? latest.current.item(latest.current.indexOf(id))
            : undefined;
        if (parent?.type === "row" && parent.open) latest.current.land(parent);
        // The button took the focus, and goes with its row as the window moves on.
        grid?.focus({ preventScroll: true });
        toggle?.(id);
      },
      press(id) {
        firstPress.current = id;
      },
      pressed: (id) => firstPress.current === id,
    }),
    [],
  );

  const controller = useMemo<ListController>(() => {
    const current = () => {
      const index = cursorAt();
      const target = index < 0 ? undefined : latest.current.item(index);
      return target?.id === latest.current.cursor ? target : undefined;
    };
    const go = (
      index: number,
      step: 1 | -1,
      extend = false,
      toParent = false,
    ) => {
      const {
        length: count,
        cursor: id,
        marked: marks,
        query: source,
      } = latest.current;
      if (count === 0) return;
      const target = Math.min(Math.max(index, 0), count - 1);
      const landing = reach(latest.current, target, step, toParent);
      // Past it to the end there are captions alone, which the scroll still shows.
      if (landing < 0) {
        virtualizer.scrollToIndex(target);
        return;
      }
      show(landing);
      setWanted({
        index: landing,
        cursor: id,
        marked: marks,
        query: source,
        ...(extend && id !== undefined && { from: { id, index: cursorAt() } }),
        step,
        toParent,
      });
    };
    return {
      move(delta, extend) {
        const index = cursorAt();
        if (index >= 0) {
          go(index + delta, delta < 0 ? -1 : 1, extend);
          return;
        }
        const top = virtualizer.getVirtualItemForOffset(
          (virtualizer.scrollOffset ?? 0) + HEADER_HEIGHT,
        );
        go(top?.index ?? 0, 1, extend);
      },
      moveToEdge(edge) {
        if (edge === "first") go(0, 1);
        else go(latest.current.length - 1, -1);
      },
      activate() {
        setWanted(undefined);
        const target = current();
        if (target?.type === "group") latest.current.onToggle?.(target.id);
        else if (target?.type === "row")
          (latest.current.onEnter ?? latest.current.onActivate)(
            target.id,
            target.data,
          );
      },
      toggleMark() {
        setWanted(undefined);
        const target = current();
        const { marked: marks, onMark: mark } = latest.current;
        if (
          target?.type === "row" &&
          target.open === undefined &&
          marks &&
          mark
        )
          mark([target.id], !marks.has(target.id));
      },
      collapse() {
        setWanted(undefined);
        const index = cursorAt();
        const target = current();
        if (target && target.type !== "caption" && target.open === true) {
          latest.current.onToggle?.(target.id);
          return;
        }
        if (target?.type === "group") return;
        if (target?.type === "row" && target.child) {
          go(index - 1, -1, false, true);
          return;
        }
        for (let up = index - 1; up >= 0; up--) {
          const above = latest.current.item(up);
          if (!above) return;
          if (above.type === "group") {
            go(up, -1);
            return;
          }
        }
      },
      expand() {
        setWanted(undefined);
        const target = current();
        if (target && target.type !== "caption" && target.open === false)
          latest.current.onToggle?.(target.id);
      },
    };
  }, [virtualizer, cursorAt, show]);

  useEffect(() => {
    if (!element || !register) return;
    return register(element, controller);
  }, [element, register, controller]);

  const marking = marked !== undefined && onMark !== undefined;
  const widthOf = (column: GridColumn) => widths[column.id] ?? column.width;
  const fills = (column: GridColumn) =>
    column.fill === true && widths[column.id] === undefined;
  const filler = !columns.some(fills);
  const track = (column: GridColumn) => {
    const least = `${String(widthOf(column))}px`;
    if (fills(column)) return `minmax(${least}, 1fr)`;
    if (column.most === undefined || widths[column.id] !== undefined)
      return least;
    return `minmax(${least}, ${String(column.most)}px)`;
  };
  const template = [
    ...(marking ? [`${String(MARK_WIDTH)}px`] : []),
    ...columns.map(track),
    ...(filler ? ["minmax(0, 1fr)"] : []),
    `${String(ACTIONS_WIDTH)}px`,
  ].join(" ");
  const textStart =
    CELL_PADDING + (tree ? CHEVRON_WIDTH : 0) + (columns[0]?.lead ?? 0);
  const sortBy = (column: GridColumn) => {
    const first = column.descendFirst === true;
    const sorted = sort?.column === column.id;
    if (props.ownOrder && sorted && sort.descending !== first)
      props.onSort?.(null);
    else
      props.onSort?.({
        column: column.id,
        descending: sorted ? !sort.descending : first,
      });
  };
  const minWidth =
    (marking ? MARK_WIDTH : 0) +
    columns.reduce((sum, column) => sum + widthOf(column), 0) +
    ACTIONS_WIDTH;
  // A held first column that reaches the actions column would lie over the
  // rows' ⋯ and the choice of columns.
  const holding =
    shown > 0 &&
    minWidth > shown &&
    (marking ? MARK_WIDTH : 0) +
      (columns[0] ? widthOf(columns[0]) : 0) +
      ACTIONS_WIDTH <=
      shown;
  // The menu's trigger wraps every row, and opens the selected row's menu
  // unless a row prevents the event's default.
  const withoutMenu = (event: SyntheticEvent) => {
    event.preventDefault();
  };
  const anyMarked = (marked?.size ?? 0) > 0;
  let room = 0;
  for (const column of [...columns].reverse()) {
    if (column.coverable !== true) break;
    room += widthOf(column);
  }
  // Icons lie over the free room at the rows' end too, which is what the
  // columns leave once those with a `most` have grown to it.
  if (filler && shown > 0) {
    const growth = columns.reduce(
      (sum, column) =>
        widths[column.id] === undefined && column.most !== undefined
          ? sum + Math.max(0, column.most - column.width)
          : sum,
      0,
    );
    room += Math.max(0, shown - minWidth - growth);
  }
  const cellClasses = useMemo(
    () =>
      columns.map((column) =>
        cn(
          "px-2",
          !column.wraps && "truncate",
          column.align === "end" && "text-right",
          column.numeric && "tabular-nums",
        ),
      ),
    [columns],
  );

  let active: number | undefined;
  const rows: ReactNode[] = [];
  for (const at of virtual) {
    const target = item(at.index);
    const top = at.start - HEADER_HEIGHT;
    const place = {
      transform: `translateY(${String(top)}px)`,
      height: at.size,
    };
    if (!target) {
      rows.push(
        <div
          key={`pending-${String(at.index)}`}
          role="row"
          aria-rowindex={at.index + 2}
          onContextMenu={withoutMenu}
          className="absolute inset-x-0 top-0 grid items-center"
          style={{ ...place, gridTemplateColumns: template }}
        >
          {marking && <div role="gridcell" />}
          {columns.map((column) => (
            <div key={column.id} role="gridcell" className="px-2">
              <Skeleton className="h-2.5 w-3/5" />
            </div>
          ))}
          {filler && <div role="gridcell" />}
          <div role="gridcell" />
        </div>,
      );
      continue;
    }
    if (target.type === "caption") {
      rows.push(
        <div
          key={target.id}
          role="row"
          aria-rowindex={at.index + 2}
          onContextMenu={withoutMenu}
          className="absolute inset-x-0 top-0 flex items-end pb-1 text-2xs font-semibold text-support"
          style={place}
        >
          <div
            role="gridcell"
            className="sticky truncate"
            style={{
              left: (marking ? MARK_WIDTH : 0) + CELL_PADDING,
              marginLeft: (marking ? MARK_WIDTH : 0) + CELL_PADDING,
            }}
          >
            {target.text}
          </div>
        </div>,
      );
      continue;
    }
    const isCursor = target.id === cursor;
    if (isCursor) active = at.index;
    if (target.type === "group") {
      const Chevron = target.open ? ChevronDown : ChevronRight;
      rows.push(
        <div
          key={target.id}
          id={rowId(at.index)}
          role="row"
          aria-rowindex={at.index + 2}
          aria-expanded={target.open}
          aria-selected={!anyMarked && isCursor}
          data-cursor={isCursor || undefined}
          onClick={() => {
            setCursor(target.id);
            onToggle?.(target.id);
          }}
          onContextMenu={withoutMenu}
          className={cn(
            "absolute inset-x-0 top-0 flex items-center border-b border-border bg-shell text-xs hover:bg-row-hover",
            isCursor &&
              "group-focus/grid:bg-selected group-focus/grid:hover:bg-selected",
          )}
          style={place}
        >
          <div
            role="gridcell"
            className="flex min-w-0 flex-1 items-center gap-2 px-2"
          >
            <Chevron aria-hidden className="size-3.5 shrink-0 text-support" />
            {group?.(target.data)}
          </div>
        </div>,
      );
      continue;
    }
    const lined = target.lined === true;
    rows.push(
      <GridRow
        key={target.id}
        domId={rowId(at.index)}
        rowIndex={at.index + 2}
        top={top}
        height={at.size}
        id={target.id}
        data={target.data}
        tone={target.tone}
        level={tree ? (target.child ? 2 : 1) : undefined}
        open={target.open}
        lined={lined}
        line={line}
        textStart={textStart}
        heldWidth={lined && holding ? shown : undefined}
        hasMenu={target.menu !== false}
        cursor={isCursor}
        marked={marked?.has(target.id) === true}
        anyMarked={anyMarked}
        marking={marking}
        holding={holding}
        filler={filler}
        canOpen={onOpen !== undefined}
        template={template}
        columns={columns}
        classes={cellClasses}
        cell={cell}
        flashes={flash?.(target.id)}
        act={act}
      />,
    );
  }
  const live: GridLive = {
    menu,
    inline: inline && ((data) => inline(data as R)),
    onRest: onRest && ((data) => onRest(data as R)),
    room,
    select: (id, data) => {
      act.select(id, data as R);
    },
  };

  return (
    <div
      ref={setElement}
      role={tree ? "treegrid" : "grid"}
      tabIndex={0}
      aria-label={label}
      onPointerDown={() => {
        setWanted(undefined);
      }}
      onMouseDownCapture={(event) => {
        if (event.detail <= 1) firstPress.current = undefined;
      }}
      aria-rowcount={length + 1}
      aria-multiselectable={marking || undefined}
      aria-activedescendant={active === undefined ? undefined : rowId(active)}
      className="group/grid h-full min-h-0 overflow-auto outline-none"
    >
      <div
        role="row"
        aria-rowindex={1}
        className="group/header sticky top-0 z-10 grid items-center border-b border-border bg-editor text-xs font-semibold text-support"
        style={{
          gridTemplateColumns: template,
          minWidth,
          height: HEADER_HEIGHT,
        }}
      >
        {marking && (
          <div
            role="columnheader"
            className={holding ? MARK_HEADER_HELD : MARK_CELL}
          >
            {marked.size > 0 && (
              <MarkBox
                checked={false}
                partial
                label="Clear marks"
                onToggle={() => {
                  onMark([...marked], false);
                }}
              />
            )}
          </div>
        )}
        {columns.map((column, order) => (
          <HeaderCell
            key={column.id}
            column={column}
            width={widthOf(column)}
            {...(order === 0 && holding && { held: marking ? MARK_WIDTH : 0 })}
            sort={sort}
            onSort={
              props.onSort && column.sorts !== false
                ? () => {
                    sortBy(column);
                  }
                : undefined
            }
            onResize={
              onResize &&
              ((width) => {
                onResize(column.id, width);
              })
            }
            onFit={() => {
              if (element)
                onResize?.(
                  column.id,
                  Math.max(fitWidth(element, column.id), column.fits ?? 0),
                );
            }}
          />
        ))}
        {filler && <div role="columnheader" />}
        <div role="columnheader" className="flex items-center justify-center">
          {headerEnd}
        </div>
      </div>
      {loading ? (
        <>
          {waiting && (
            <div style={{ paddingLeft: marking ? MARK_WIDTH : 0 }}>
              <EmptyState density="inline" role="status">
                {waiting}
              </EmptyState>
            </div>
          )}
          <SkeletonRows
            template={template}
            columns={columns.length}
            marking={marking}
          />
        </>
      ) : length === 0 ? (
        empty
      ) : (
        <ActionContextMenu actions={menu}>
          <div
            className="relative"
            style={{ height: virtualizer.getTotalSize(), minWidth }}
          >
            <Live value={live}>{rows}</Live>
          </div>
        </ActionContextMenu>
      )}
    </div>
  );
}

/**
 * What a row's actions read from the grid when they show. It changes with
 * every render of the grid, as the owner's menu and handlers do, and draws
 * again only the actions mounted, never a row.
 */
interface GridLive {
  readonly menu: ActionGroups;
  readonly inline: ((data: unknown) => readonly Action[]) | undefined;
  readonly onRest: ((data: unknown) => () => void) | undefined;
  /** What the columns at the row's end that may be covered take. */
  readonly room: number;
  readonly select: (id: string, data: unknown) => void;
}

const Live = createContext<GridLive | undefined>(undefined);

function useLive(): GridLive {
  const live = useContext(Live);
  if (!live) throw new Error("a row's actions need the grid that draws them");
  return live;
}

interface RowActs<R> {
  readonly select: (id: string, data: R) => void;
  readonly activate: (id: string, data: R) => void;
  readonly open: (id: string, data: R) => void;
  readonly mark: (ids: readonly string[], on: boolean) => void;
  readonly toggle: (id: string) => void;
  /** The first press of a double click lands on a row. */
  readonly press: (id: string) => void;
  /** Whether the first press of a double click landed on that row. */
  readonly pressed: (id: string) => boolean;
}

interface GridRowProps<R> {
  readonly domId: string;
  readonly rowIndex: number;
  readonly top: number;
  readonly height: number;
  readonly id: string;
  readonly data: R;
  readonly tone: Tone | undefined;
  /** 1 or 2 in a tree; none where the grid is not one. */
  readonly level: 1 | 2 | undefined;
  readonly open: boolean | undefined;
  readonly lined: boolean;
  readonly line: ((row: R) => ReactNode) | undefined;
  /** Where the first cell's text starts, from the cell's edge. */
  readonly textStart: number;
  /** The width a second line is held to while the first cell is held. */
  readonly heldWidth: number | undefined;
  readonly hasMenu: boolean;
  readonly cursor: boolean;
  readonly marked: boolean;
  readonly anyMarked: boolean;
  readonly marking: boolean;
  readonly holding: boolean;
  readonly filler: boolean;
  readonly canOpen: boolean;
  readonly template: string;
  readonly columns: readonly GridColumn[];
  /** A cell's classes, parallel to `columns`. */
  readonly classes: readonly string[];
  readonly cell: (row: R, column: GridColumn) => ReactNode;
  readonly flashes: RowFlash | undefined;
  readonly act: RowActs<R>;
}

/**
 * A row of data. It draws again only when a prop changes, so a scroll that
 * keeps it in the window moves it as it is.
 */
const GridRow = memo(function GridRow<R>({
  domId,
  rowIndex,
  top,
  height,
  id,
  data,
  tone,
  level,
  open,
  lined,
  line,
  textStart,
  heldWidth,
  hasMenu,
  cursor,
  marked,
  anyMarked,
  marking,
  holding,
  filler,
  canOpen,
  template,
  columns,
  classes,
  cell,
  flashes,
  act,
}: GridRowProps<R>) {
  const tint = marked
    ? "bg-selected"
    : cursor
      ? "bg-selected-unfocused group-focus/grid:bg-selected"
      : undefined;
  const held = holding
    ? cn(
        HELD_CELL,
        marked
          ? "before:bg-selected"
          : cursor
            ? "before:bg-selected-unfocused group-focus/grid:before:bg-selected"
            : tone
              ? BAND_HELD
              : "group-hover/row:before:bg-row-hover",
      )
    : undefined;
  const markCell = anyMarked ? MARK_CELL : MARK_CELL_REVEALING;
  const edge = held !== undefined && tone ? EDGE : undefined;
  const ends = tint ?? (tone ? BAND_ENDS : undefined);
  const parent = open !== undefined;
  // What a tree's first cell leaves before its content, beyond its padding: a
  // row without a chevron its room, and a child the parent's lead as well.
  const indent =
    level === 2
      ? textStart - CELL_PADDING
      : level === 1 && !parent
        ? CHEVRON_WIDTH
        : 0;
  const markLeft = marking ? MARK_WIDTH : 0;
  const wraps = lined && columns.some((column) => column.wraps);
  return (
    <DataRow
      id={domId}
      role="row"
      aria-rowindex={rowIndex}
      aria-selected={anyMarked ? marked : cursor}
      aria-level={level}
      aria-expanded={level === undefined ? undefined : open}
      data-cursor={cursor || undefined}
      keepActions={cursor}
      actions={hasMenu && <RowMenu id={id} data={data} cursor={cursor} />}
      icons={<RowInline id={id} data={data} tint={ends} lined={lined} />}
      line={
        lined &&
        !wraps && (
          <div
            role="gridcell"
            className={cn(
              "col-span-full row-start-2 min-w-0 self-stretch truncate pr-4 text-xs text-support",
              heldWidth !== undefined && cn("sticky left-0", edge),
            )}
            style={{ paddingLeft: markLeft + textStart, width: heldWidth }}
          >
            {line?.(data)}
          </div>
        )
      }
      onClick={(event) => {
        // A click in a menu the row opened reaches it through the portal.
        if (!event.currentTarget.contains(event.target as Node)) return;
        act.select(id, data);
        // The second click of a double-click is that click's, not one more.
        if (event.detail < 2 || !act.pressed(id)) act.activate(id, data);
      }}
      onContextMenu={(event) => {
        act.select(id, data);
        if (!hasMenu) event.preventDefault();
      }}
      onMouseDown={
        canOpen
          ? (event) => {
              if (event.detail > 1) event.preventDefault();
              else act.press(id);
            }
          : undefined
      }
      onDoubleClick={
        canOpen
          ? (event) => {
              const { target: hit } = event;
              if (
                act.pressed(id) &&
                hit instanceof Element &&
                event.currentTarget.contains(hit) &&
                !hit.closest("button, a, input, [data-mark]")
              )
                act.open(id, data);
            }
          : undefined
      }
      data-tone={tone}
      className={cn(
        "group/row absolute inset-x-0 top-0 grid items-center",
        tint ?? (tone ? BAND : "hover:bg-row-hover"),
        tone && EDGE,
      )}
      style={{
        transform: `translateY(${String(top)}px)`,
        height,
        gridTemplateColumns: template,
        ...(lined && {
          gridTemplateRows: `${String(height - LINE_HEIGHT)}px ${String(LINE_HEIGHT)}px`,
        }),
      }}
    >
      {marking && (
        <div
          role="gridcell"
          data-mark=""
          className={held ? cn(markCell, held, edge, "left-0") : markCell}
        >
          {!parent && (
            <MarkBox
              checked={marked}
              label={marked ? "Unmark row" : "Mark row"}
              onToggle={() => {
                act.mark([id], !marked);
              }}
            />
          )}
        </div>
      )}
      {columns.map((column, order) => {
        const since = flashes?.get(column.id);
        const first = order === 0;
        const nested = first && level !== undefined;
        return (
          <div
            key={column.id}
            role="gridcell"
            data-column={column.id}
            style={
              first
                ? {
                    ...(held && { left: markLeft }),
                    ...(indent > 0 && { paddingLeft: CELL_PADDING + indent }),
                  }
                : undefined
            }
            className={cn(
              classes[order],
              column.wraps &&
                (lined
                  ? "row-span-2 mt-0.75 line-clamp-2 self-start"
                  : "truncate"),
              nested && "flex items-center",
              first && held,
              first && !marking && edge,
            )}
          >
            {first && parent && (
              <button
                type="button"
                tabIndex={-1}
                aria-label={open ? "Collapse" : "Expand"}
                onClick={(event) => {
                  event.stopPropagation();
                  act.toggle(id);
                }}
                className="mr-1.5 -ml-1 flex size-5 shrink-0 items-center justify-center rounded-sm text-support hover:bg-row-active hover:text-content"
              >
                <ChevronRight
                  aria-hidden
                  className={cn(
                    "size-3.5 transition-transform duration-100",
                    open && "rotate-90",
                  )}
                />
              </button>
            )}
            <span
              key={since ?? "steady"}
              data-fit={column.id}
              data-inset={
                nested ? (parent ? CHEVRON_WIDTH : indent) : undefined
              }
              className={cn(
                "-mx-1 rounded-sm px-1",
                nested && "min-w-0 truncate",
                since !== undefined &&
                  "relative isolate before:absolute before:inset-0 before:-z-10 before:rounded-[inherit] before:bg-(--flash) before:opacity-0 before:animate-flash",
              )}
            >
              {cell(data, column)}
            </span>
          </div>
        );
      })}
      {filler && <div role="gridcell" />}
    </DataRow>
  );
}) as <R>(props: GridRowProps<R>) => ReactNode;

function RowMenu({
  id,
  data,
  cursor,
}: {
  id: string;
  data: unknown;
  cursor: boolean;
}) {
  const { menu, select } = useLive();
  if (menu.length === 0) return null;
  return (
    <ActionDropdown
      actions={menu}
      label="Row actions"
      onOpen={() => {
        select(id, data);
      }}
    >
      <button
        type="button"
        onClick={(event) => {
          event.stopPropagation();
        }}
        className={cn(
          "flex size-6 items-center justify-center rounded-md text-support opacity-0 outline-none group-hover/row:opacity-100 hover:bg-row-hover hover:text-content focus-visible:opacity-100 focus-visible:shadow-[var(--focus-ring)] data-[state=open]:bg-row-hover data-[state=open]:opacity-100",
          cursor && "opacity-100",
        )}
      >
        <Ellipsis aria-hidden className="size-3.5" />
      </button>
    </ActionDropdown>
  );
}

function RowInline({
  id,
  data,
  tint,
  lined,
}: {
  id: string;
  data: unknown;
  tint: string | undefined;
  lined: boolean;
}) {
  const { inline, onRest, room, select } = useLive();
  const actions = inline?.(data) ?? [];
  if (actions.length === 0 || room < iconsWidth(actions.length)) return null;
  return (
    <RowIcons
      tint={tint}
      lined={lined}
      actions={actions.map(({ keys: _, ...action }) => ({
        ...action,
        run: () => {
          select(id, data);
          action.run();
        },
      }))}
      onShow={onRest && (() => onRest(data))}
    />
  );
}

/**
 * A row whose last cell holds its actions, mounted only while they can be
 * reached: one Tooltip per action and a menu on each of a window's rows cost
 * more to render, on every frame of a scroll, than all of the rows' cells.
 * Its icons mount once the pointer has rested on it.
 */
function DataRow({
  keepActions,
  actions,
  icons,
  line,
  children,
  ...row
}: ComponentProps<"div"> & {
  keepActions: boolean;
  actions: ReactNode;
  icons: ReactNode;
  /** A second line, after the cells so that they stay under their titles. */
  line: ReactNode;
}) {
  const [pointed, setPointed] = useState(false);
  const [rested, setRested] = useState(false);
  const [focused, setFocused] = useState(false);
  const shown = keepActions || pointed || focused;
  useEffect(() => {
    if (!pointed) return;
    const timer = setTimeout(() => {
      setRested(true);
    }, HOVER_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [pointed]);
  return (
    <div
      {...row}
      onPointerEnter={() => {
        setPointed(true);
      }}
      onPointerLeave={() => {
        setPointed(false);
        setRested(false);
      }}
      onFocus={() => {
        setFocused(true);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget))
          setFocused(false);
      }}
    >
      {children}
      <div role="gridcell" className="flex items-center justify-center">
        {shown && actions}
        {rested && icons}
      </div>
      {line}
    </div>
  );
}

/** A row's icons over its end; `onShow` runs once they show, and what it returns once they go. */
function RowIcons({
  tint,
  lined,
  actions,
  onShow,
}: {
  tint: string | undefined;
  /** The icons lie over the row's cells, not over its second line. */
  lined: boolean;
  actions: readonly Action[];
  onShow: (() => () => void) | undefined;
}) {
  const show = useEffectEvent(() => onShow?.());
  useEffect(() => show(), []);
  return (
    <div
      className="absolute top-0 z-[2] flex items-center bg-editor"
      style={{
        right: ACTIONS_WIDTH - ICONS_REACH,
        bottom: lined ? LINE_HEIGHT : 0,
      }}
    >
      <div className={cn("flex h-full items-center bg-row-hover pl-2", tint)}>
        <InlineActions actions={actions} />
      </div>
    </div>
  );
}

/** A grid's skeleton before its columns are known. */
export function GridSkeleton() {
  return (
    <SkeletonRows
      template="minmax(0,2fr) minmax(0,1fr) minmax(0,1fr) minmax(0,1fr)"
      columns={4}
      marking={false}
    />
  );
}

function SkeletonRows({
  template,
  columns,
  marking,
}: {
  template: string;
  columns: number;
  marking: boolean;
}) {
  return (
    <div aria-busy>
      {Array.from({ length: 12 }, (_, row) => (
        <div
          key={row}
          className="grid items-center"
          style={{ height: ROW_HEIGHT, gridTemplateColumns: template }}
        >
          {marking && <div />}
          {Array.from({ length: columns }, (_, column) => (
            <div key={column} className="px-2">
              <Skeleton
                className="h-2.5"
                style={{
                  width: `${String(40 + ((row * 7 + column * 13) % 45))}%`,
                }}
              />
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
