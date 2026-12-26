import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, type LucideIcon } from "lucide-react";
import { cn } from "../lib/cn";
import type { ListController } from "../lib/list";
import type { Tone } from "../lib/tone";
import { moveOf, pageOf, ROW, wheelDeltas, type Move } from "./input";
import { continues, timeAfter } from "./roles";
import { useKeptSizes, useRowKeys } from "./rows";
import { StyledText, type TextMark, type TextRun } from "./StyledText";

/** One line of text, such as a log's. */
export interface TextLine {
  readonly kind: "line";
  /** Its own while it is listed, so the list keeps its place as lines come and go before it. */
  readonly key: string;
  /** A narrow column before the time, such as the generated part of a pod's name. */
  readonly tag: string;
  /** Draws the tag in the brand's colour, as a pod that just joined. */
  readonly tagAccent?: boolean;
  readonly time: string;
  /** A warning or an error tints the line and marks its edge. */
  readonly tone?: "warn" | "error";
  readonly text: string;
  readonly runs: readonly TextRun[];
  readonly marks: readonly TextMark[];
}

/** A line between lines that says what happened: a container ended, a pod joined. */
export interface MarkerLine {
  readonly kind: "marker";
  readonly key: string;
  readonly icon: LucideIcon;
  readonly tone?: Tone;
  readonly tag?: string;
  readonly text: string;
}

export type LineItem = TextLine | MarkerLine;

/**
 * The lines a list asks for: the last ones while it follows; paused, those
 * around the line it keeps in place, wherever lines before it moved it, or
 * a range until it has one.
 */
export type LineWindow =
  | { readonly tail: number }
  | { readonly start: number; readonly end: number }
  | {
      readonly around: string;
      readonly before: number;
      readonly after: number;
    };

/** Where a paused list stands, or is going: the key of its top line, or of the line a reveal centres, and how far that line's start lies above the list's top, negative below it. */
export interface LinePlace {
  readonly key: string;
  readonly offset: number;
}

/** Where the line a window was asked around stands: at its index, or where it would stand if the view kept it. */
export interface LineAround {
  readonly key: string;
  readonly index: number;
}

/** Lines asked for beyond the visible ones. */
const OVERSCAN = 40;
/** How far the top may move from the line a window was asked around before it asks again, so a scroll asks now and then. */
const DRIFT = 25;

/**
 * What a list does about its place, each with the window it asks for
 * (ARCHITECTURE 4.6): following, it keeps the end in view and asks for the
 * tail; a seek wants a line that is not loaded yet, a place to go back to
 * or a line to reveal, and asks around it; a hold keeps a line `offset` px
 * above the top wherever lines before it move it, and asks around `asked`;
 * after a jump past the loaded lines it asks for the visible ones by index
 * until its top line is loaded.
 */
type Mode =
  | { readonly kind: "follow" }
  | {
      readonly kind: "seek";
      readonly key: string;
      readonly offset: number | "centre";
    }
  | {
      readonly kind: "hold";
      readonly key: string;
      readonly offset: number;
      readonly asked: string;
    }
  | { readonly kind: "jump" };

const FOLLOW: Mode = { kind: "follow" };
const JUMP: Mode = { kind: "jump" };

function askedBy(mode: Mode): string | undefined {
  switch (mode.kind) {
    case "seek":
      return mode.key;
    case "hold":
      return mode.asked;
    case "follow":
    case "jump":
      return undefined;
  }
}

const NEVER = () => false;

function maxOf(element: HTMLElement): number {
  return Math.max(0, element.scrollHeight - element.clientHeight);
}

function maxLeftOf(element: HTMLElement): number {
  return Math.max(0, element.scrollWidth - element.clientWidth);
}

/** Whether `top` stands within a row of the end, where the list follows. */
function nearEnd(element: HTMLElement, top: number): boolean {
  return maxOf(element) - top < ROW;
}

/** Whether a scroll from `from` to `to` goes down to within a row of the end, which follows again. */
function reachesEnd(element: HTMLElement, from: number, to: number): boolean {
  return to > from && nearEnd(element, to);
}

/** The offset that centres a line `size` px tall in the list. */
function centred(element: HTMLElement, size: number): number {
  return -(element.clientHeight - size) / 2;
}

/** Whether a scroll by `delta` from `at` moves within `[0, max]`. */
function within(delta: number, at: number, max: number): boolean {
  return delta < 0 ? at > 0 : delta > 0 && at < max;
}

/**
 * A virtualized list of text lines, of which only a window is loaded
 * (ARCHITECTURE 4.6): it follows the end until the person scrolls up, and
 * paused it keeps its top line in place by its key, however many lines
 * enter or leave before it, and when it shows again after a remount.
 */
export function LineList({
  label,
  total,
  start,
  items,
  around,
  follow,
  wrap,
  timestamps,
  tagWidth,
  fresh,
  initialPlace,
  reveal,
  onWindow,
  onFollowChange,
  onPlace,
  register,
  mac = false,
  className,
}: {
  label: string;
  total: number;
  /** The index of `items[0]`. */
  start: number;
  items: readonly LineItem[];
  /** Present when the items answer a window asked around a line. */
  around?: LineAround | undefined;
  follow: boolean;
  wrap: boolean;
  timestamps: boolean;
  /** The tag column's width in characters. */
  tagWidth: number;
  /** Lines that came while paused, on a button that follows again. */
  fresh: number;
  /** Where the list stood or was going when it last paused, which it goes back to when it mounts paused. */
  initialPlace?: LinePlace | undefined;
  /**
   * A line to scroll to, such as a search step's match, each time its
   * token changes while the list is paused, after the one it mounts with;
   * one not loaded is asked for around its key first.
   */
  reveal?: { readonly key: string; readonly token: number } | undefined;
  onWindow: (window: LineWindow) => void;
  onFollowChange: (follow: boolean) => void;
  /** Where the paused list stands, or the line it reveals, for `initialPlace`. */
  onPlace: (place: LinePlace) => void;
  /** Scopes the list's keys while it is mounted and routes the list commands to it, as a grid's. */
  register?: (element: HTMLElement, controller: ListController) => () => void;
  /**
   * On macOS, where WebKit scrolls a wheel with ⌃, or with ⇧ and no
   * `deltaX`, along its own axis, the list takes it as any other wheel;
   * elsewhere a ⇧ wheel goes sideways, as VS Code turns it off macOS, and a
   * ⌃ wheel is the engine's.
   */
  mac?: boolean;
  className?: string;
}) {
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [height, setHeight] = useState(0);
  const [initial] = useState<Mode>(() =>
    follow
      ? FOLLOW
      : initialPlace
        ? { kind: "seek", key: initialPlace.key, offset: initialPlace.offset }
        : JUMP,
  );
  const mode = useRef(initial);
  /** The line the window is asked around, so that it is asked again when it changes. */
  const [asked, setAsked] = useState(askedBy(initial));
  /** A reveal it mounts with was done before it mounted. */
  const revealed = useRef(reveal?.token);
  /** Follows again only when `follow` turns on, not while a pause the person made is on its way to it. */
  const followed = useRef(follow);
  /** Where the list's own writes left `scrollTop`, as read back, or where the person's scroll it took in did: a scroll elsewhere is the person's. */
  const known = useRef(0);
  /** Hidden, the list has no layout to place its lines in; shown again, it places them anew. */
  const hidden = useRef(false);
  const rows = Math.ceil(height / ROW);
  const { keyOf, kept } = useRowKeys(
    start,
    items.map((item) => item.key),
    total,
    follow ? rows + OVERSCAN : total,
  );
  const virtualizer = useVirtualizer({
    count: total,
    getScrollElement: () => element,
    estimateSize: () => ROW,
    getItemKey: keyOf,
    overscan: 10,
    initialRect: { width: 0, height: 400 },
  });
  // The list scrolls itself (ARCHITECTURE 4.6): virtual-core would move it
  // by the size a row above the top was measured at.
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = NEVER;
  // virtual-core leaves a row that mounts during a scroll, as each does
  // while the list follows, to its ResizeObserver, whose render comes a
  // frame late: measured here, the row stands right in the first one.
  const measure = useCallback(
    (row: HTMLDivElement | null) => {
      virtualizer.measureElement(row);
      if (row)
        virtualizer.resizeItem(
          virtualizer.indexFromElement(row),
          row.offsetHeight,
        );
    },
    [virtualizer],
  );
  const virtual = virtualizer.getVirtualItems();
  const size = virtualizer.getTotalSize();
  const first = virtual[0]?.index ?? 0;
  const last = virtual[virtual.length - 1]?.index ?? first;

  const enter = (next: Mode) => {
    mode.current = next;
    setAsked(askedBy(next));
  };
  const hold = (key: string, offset: number, ask: string) => {
    enter({ kind: "hold", key, offset, asked: ask });
    onPlace({ key, offset });
  };
  const indexOf = (key: string) => {
    const found = items.findIndex((item) => item.key === key);
    return found < 0 ? undefined : start + found;
  };
  const standsAt = (key: string) =>
    indexOf(key) ?? (around?.key === key ? around.index : undefined);
  // Placed by its own start: with wrap, the line that held its old index
  // is another height.
  const startOf = (index: number) =>
    virtualizer.measurementsCache[index]?.start ?? index * ROW;
  const topLine = (scroller: HTMLElement) => {
    const top = virtualizer.getVirtualItemForOffset(scroller.scrollTop);
    const item = top && items[top.index - start];
    return item
      ? {
          key: item.key,
          index: top.index,
          offset: scroller.scrollTop - top.start,
        }
      : undefined;
  };
  const write = (scroller: HTMLElement, top: number) => {
    if (Math.abs(scroller.scrollTop - top) >= 1) scroller.scrollTop = top;
    known.current = scroller.scrollTop;
  };
  /** How far the person scrolled since the list last knew where it stood; a browser that cut the list short at its end did not. */
  const unseen = (scroller: HTMLElement) => {
    const top = scroller.scrollTop;
    if (Math.abs(top - known.current) < 1) return 0;
    if (top < known.current && Math.abs(top - maxOf(scroller)) < 1) {
      known.current = top;
      return 0;
    }
    return top - known.current;
  };
  // While `follow` is on, as when a pause the person made has not reached
  // it yet, no change of it is coming to follow by.
  const followAgain = () => {
    onFollowChange(true);
    if (follow) enter(FOLLOW);
  };
  // Following, the person's scroll up away from the end pauses, and one
  // down does not, though lines came before it got there; paused, one down
  // to the end follows again. Otherwise the list holds the line now on top.
  const personal = (scroller: HTMLElement, from: number) => {
    const top = scroller.scrollTop;
    known.current = top;
    const now = mode.current;
    if (now.kind === "follow") {
      if (top > from || nearEnd(scroller, top)) return;
      onFollowChange(false);
    } else if (reachesEnd(scroller, from, top)) {
      followAgain();
      return;
    }
    holdTop(scroller, now.kind === "hold" ? now.asked : undefined);
  };
  // Holds the line now on top, asked around `near` while it stays within
  // DRIFT of it; a top line not loaded is a jump.
  const holdTop = (scroller: HTMLElement, near?: string) => {
    const line = topLine(scroller);
    if (!line) {
      enter(JUMP);
      return;
    }
    let ask = line.key;
    if (near !== undefined) {
      const was = indexOf(near);
      if (was !== undefined && Math.abs(was - line.index) <= DRIFT) ask = near;
    }
    hold(line.key, line.offset, ask);
  };
  // The person's key moves the list at once, as their scroll; one down at
  // the end follows again.
  const go = (scroller: HTMLElement, top: number) => {
    const from = known.current;
    scroller.scrollTop = top;
    if (unseen(scroller) !== 0) personal(scroller, from);
    else if (reachesEnd(scroller, from, top)) followAgain();
  };
  const move = (scroller: HTMLElement, to: Move) => {
    if (to === "last") followAgain();
    else if (to === "first") go(scroller, 0);
    else {
      const page = pageOf(scroller.clientHeight);
      go(scroller, scroller.scrollTop + (to === "down" ? page : -page));
    }
  };
  /** What the engine's whole-pixel `scrollTop` and `scrollLeft` dropped of the wheel's deltas, carried to the next one. */
  const rest = useRef({ x: 0, y: 0 });
  // The person's wheel pauses at once, or follows again once its delta
  // reaches the end: lines that come before its scroll event move the end.
  // While the list can scroll that way it scrolls by the wheel itself, as
  // xterm.js does, since WebKit drops a wheel's own scroll at the list's
  // next write; that scroll is the person's, so a layout change before its
  // scroll event carries it in the write that holds the line. A wheel the
  // browser does not let it cancel the browser scrolls by, maybe before it
  // dispatches it, so its delta counts from where the list last stood.
  const wheel = (scroller: HTMLElement, event: WheelEvent) => {
    const deltas = wheelDeltas(
      event,
      mac,
      scroller.clientWidth,
      scroller.clientHeight,
    );
    if (!deltas) return;
    const { dx, dy } = deltas;
    const left = scroller.scrollLeft;
    const top = scroller.scrollTop;
    const from = event.cancelable ? top : known.current;
    if (follow) {
      if (dy < 0) onFollowChange(false);
    } else if (reachesEnd(scroller, from, from + dy)) onFollowChange(true);
    if (!event.cancelable) return;
    const sideways = within(dx, left, maxLeftOf(scroller));
    const vertical = within(dy, top, maxOf(scroller));
    if (!sideways && !vertical) return;
    event.preventDefault();
    if (sideways) {
      const to = Math.min(
        Math.max(0, left + rest.current.x + dx),
        maxLeftOf(scroller),
      );
      scroller.scrollLeft = to;
      rest.current.x = to - scroller.scrollLeft;
    }
    if (vertical) {
      const to = Math.min(
        Math.max(0, top + rest.current.y + dy),
        maxOf(scroller),
      );
      scroller.scrollTop = to;
      rest.current.y = to - scroller.scrollTop;
    }
  };

  useEffect(() => {
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setHeight(entry.contentRect.height);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
    };
  }, [element]);

  const askWindow = useEffectEvent(() => {
    const now = mode.current;
    if (now.kind === "follow") onWindow({ tail: rows + OVERSCAN });
    else if (now.kind === "jump")
      onWindow({ start: Math.max(0, first - OVERSCAN), end: last + OVERSCAN });
    else
      onWindow({
        around: now.kind === "seek" ? now.key : now.asked,
        before: OVERSCAN,
        after: rows + OVERSCAN,
      });
  });
  useEffect(() => {
    askWindow();
  }, [follow, asked, rows, first, last, onWindow]);

  // After every change of the layout, the list places its lines: following,
  // at the end; paused, the line it holds at its offset, the line it seeks
  // once it is loaded or the answer says where it would stand. A scroll of
  // the person's whose event has not come yet moves the place with it.
  const arrange = (scroller: HTMLElement, shown: boolean) => {
    // The rows this commit measured moved the lines below them, which the
    // sizer shows only once it renders again: asking for the total rebuilds
    // the starts `startOf` reads, and says how far the list scrolls.
    const measured = virtualizer.getTotalSize();
    const max = Math.max(0, maxOf(scroller) + measured - size);
    // A step pauses as it reveals: a token that comes while following is
    // not a step's.
    const untaken = reveal !== undefined && reveal.token !== revealed.current;
    if (untaken) revealed.current = reveal.token;
    const revealing = untaken && !follow;
    if (revealing) {
      enter({ kind: "seek", key: reveal.key, offset: "centre" });
      onPlace({ key: reveal.key, offset: centred(scroller, ROW) });
    }
    if (follow !== followed.current) {
      followed.current = follow;
      if (follow) enter(FOLLOW);
    }
    const from = known.current;
    if (shown || revealing) known.current = scroller.scrollTop;
    const moved = unseen(scroller);
    const now = mode.current;
    if (now.kind === "hold") {
      const index = standsAt(now.key);
      if (index !== undefined) {
        const begin = startOf(index);
        const at = begin + now.offset;
        // What the end cuts short is where the list now stands.
        const top = Math.min(Math.max(0, at + moved), max);
        write(scroller, top);
        if (moved !== 0) personal(scroller, at);
        else if (top !== at) hold(now.key, top - begin, now.asked);
      } else if (moved !== 0) personal(scroller, from);
      else if (around?.key === now.asked && now.asked !== now.key)
        enter({ ...now, asked: now.key });
      return;
    }
    if (moved !== 0) {
      personal(scroller, from);
      if (now.kind !== "follow" || mode.current.kind !== "follow") return;
    }
    if (now.kind === "follow") {
      if (follow || shown) write(scroller, max);
      if (!follow) holdTop(scroller);
      return;
    }
    if (now.kind === "jump") {
      if (shown) write(scroller, from);
      holdTop(scroller);
      return;
    }
    const index = standsAt(now.key);
    if (index === undefined) return;
    const begin = startOf(index);
    const offset =
      now.offset === "centre"
        ? centred(scroller, virtualizer.measurementsCache[index]?.size ?? ROW)
        : now.offset;
    const at = Math.min(Math.max(0, begin + offset), max);
    write(scroller, at);
    hold(now.key, at - begin, now.key);
  };
  const settle = useEffectEvent(() => {
    if (!element) return;
    if (element.clientHeight === 0) {
      hidden.current = true;
      return;
    }
    arrange(element, hidden.current);
    hidden.current = false;
  });
  useLayoutEffect(() => {
    settle();
  });

  useEffect(() => {
    virtualizer.measure();
  }, [wrap, virtualizer]);

  useKeptSizes(virtualizer, kept);

  const wheeled = useEffectEvent((event: WheelEvent) => {
    if (element) wheel(element, event);
  });
  useEffect(() => {
    if (!element) return;
    const listener = (event: WheelEvent) => {
      wheeled(event);
    };
    element.addEventListener("wheel", listener, { passive: false });
    return () => {
      element.removeEventListener("wheel", listener);
    };
  }, [element]);

  const keyed = useEffectEvent((to: Move | number) => {
    if (!element) return;
    if (typeof to === "number") go(element, element.scrollTop + to * ROW);
    else move(element, to);
  });
  useEffect(() => {
    if (!element || !register) return;
    return register(element, {
      move: (delta) => {
        keyed(delta);
      },
      moveToEdge: (edge) => {
        keyed(edge);
      },
      activate: () => undefined,
    });
  }, [element, register]);

  return (
    <div className={cn("relative min-h-0", className)}>
      <div
        ref={setElement}
        role="log"
        aria-label={label}
        tabIndex={0}
        onScroll={() => {
          if (!element || hidden.current || element.clientHeight === 0) return;
          const from = known.current;
          if (unseen(element) !== 0) personal(element, from);
        }}
        onKeyDown={(event) => {
          const to = moveOf(event);
          if (!to) return;
          event.preventDefault();
          move(event.currentTarget, to);
        }}
        className="h-full overflow-auto py-1 font-mono text-prose outline-none [overflow-anchor:none] focus-visible:shadow-[inset_var(--focus-ring)]"
      >
        <div
          className={cn("relative", !wrap && "w-max min-w-full")}
          style={{ height: size }}
        >
          {virtual.map((row) => {
            const item = items[row.index - start];
            return (
              <div
                key={row.key}
                data-index={row.index}
                ref={wrap ? measure : undefined}
                className="absolute left-0 w-full"
                style={{ transform: `translateY(${String(row.start)}px)` }}
              >
                {item === undefined ? (
                  <div style={{ height: ROW }} />
                ) : item.kind === "marker" ? (
                  <Marker item={item} />
                ) : (
                  <Line
                    item={item}
                    above={items[row.index - start - 1]}
                    wrap={wrap}
                    timestamps={timestamps}
                    tagWidth={tagWidth}
                  />
                )}
              </div>
            );
          })}
        </div>
      </div>
      {!follow && fresh > 0 && (
        <button
          type="button"
          onClick={() => {
            onFollowChange(true);
          }}
          className="absolute right-4 bottom-3 inline-flex h-6.5 items-center gap-1.5 rounded-full bg-brand-fill px-2.5 text-xs text-brand-foreground shadow-lg outline-none focus-visible:shadow-[var(--focus-ring)]"
        >
          <ArrowDown aria-hidden className="size-3" />
          {fresh.toLocaleString("en")} new {fresh === 1 ? "line" : "lines"}
        </button>
      )}
    </div>
  );
}

function Line({
  item,
  above,
  wrap,
  timestamps,
  tagWidth,
}: {
  item: TextLine;
  above: LineItem | undefined;
  wrap: boolean;
  timestamps: boolean;
  tagWidth: number;
}) {
  const { same, changed } = timeAfter(item.time, above);
  return (
    <div
      style={{
        gridTemplateColumns: `${String(tagWidth)}ch ${timestamps ? "12ch " : ""}minmax(0, 1fr)`,
      }}
      className={cn(
        "grid gap-x-2.5 pr-3 pl-3",
        item.tone === "warn" && "bg-warn/7 shadow-[inset_2px_0_0_var(--warn)]",
        item.tone === "error" &&
          "bg-error/8 shadow-[inset_2px_0_0_var(--error)]",
      )}
    >
      <span
        className={cn(
          "truncate",
          item.tagAccent ? "text-brand" : "text-support",
        )}
      >
        {item.tag}
      </span>
      {timestamps && (
        <span className="text-quiet tabular-nums">
          {same}
          <span className="text-support">{changed}</span>
        </span>
      )}
      <span
        className={cn(
          wrap ? "break-all whitespace-pre-wrap" : "whitespace-pre",
          continues(item.text) ? "text-support" : "text-content",
        )}
      >
        <StyledText text={item.text} runs={item.runs} marks={item.marks} />
      </span>
    </div>
  );
}

function Marker({ item }: { item: MarkerLine }) {
  const Icon = item.icon;
  return (
    <div
      style={{ height: ROW }}
      className="flex items-center gap-2 border-y border-dashed border-border px-3 font-sans text-xs text-support"
    >
      <Icon
        aria-hidden
        className={cn(
          "size-3 shrink-0",
          item.tone === "error" && "text-error",
          item.tone === "warn" && "text-warn-foreground",
        )}
      />
      {item.tag && <span className="font-mono">{item.tag}</span>}
      <span className="truncate">{item.text}</span>
    </div>
  );
}
