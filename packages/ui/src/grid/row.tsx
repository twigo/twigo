import {
  memo,
  useEffect,
  useEffectEvent,
  useState,
  type ComponentProps,
  type ReactNode,
} from "react";
import { ChevronRight, Ellipsis } from "lucide-react";
import { cn } from "../lib/cn";
import type { Tone } from "../lib/tone";
import {
  ActionDropdown,
  InlineActions,
  type Action,
} from "../components/actions";
import { CHEVRON_WIDTH } from "./fit";
import { MarkBox } from "./header";
import { useLive } from "./live";
import { LINE_HEIGHT } from "./runs";
import type { GridColumn, RowFlash } from "./types";

export const CELL_PADDING = 8;
export const MARK_WIDTH = 28;
export const ACTIONS_WIDTH = 32;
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
export const MARK_CELL = "flex items-center justify-center";
const MARK_CELL_REVEALING = `${MARK_CELL} [&>button]:opacity-0 group-hover/row:[&>button]:opacity-100 focus-within:[&>button]:opacity-100`;
/** How long the pointer rests on a row before its icons show, so that a pass over the rows shows none. */
const HOVER_MS = 60;

/** How far the icons reach into the actions column: they end 2 px before the ⋯ button, which sits 4 px inside it. */
const ICONS_REACH = 2;

/** The width of `count` icons over a row's columns: 24 px each, 2 px apart, after 8 px, less what reaches into the actions column. */
const iconsWidth = (count: number) =>
  8 + count * 24 + (count - 1) * 2 - ICONS_REACH;

export interface RowActs<R> {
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
export const GridRow = memo(function GridRow<R>({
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
