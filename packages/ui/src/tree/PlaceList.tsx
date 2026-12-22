import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ChevronRight, type LucideIcon } from "lucide-react";
import { Count } from "../components/count";
import { StatusDot } from "../components/status-dot";
import { cn } from "../lib/cn";
import type { ListController } from "../lib/list";
import type { Tone } from "../lib/tone";

/** The numbers at the end of a row: how many stand out, in their tone, and how many there are. */
export interface PlaceRowNumbers {
  readonly marked?: {
    readonly tone: Tone;
    readonly count: number;
    /** What the tone says, for who does not see it: `failing`. */
    readonly word: string;
  };
  readonly total?: number;
  /** They are out of date, and dim where the new ones are late. */
  readonly stale?: boolean;
}

/** A run of rows under a label: a folded one has the numbers that sum it up. */
type Folding = { readonly id: string; readonly label: string } & (
  | { readonly open: true }
  | { readonly open: false; readonly numbers?: PlaceRowNumbers }
);

/** A row of a list of places as it shows: the owner flattens what is open. */
export type PlaceRow =
  | (Folding & {
      readonly kind: "caption";
      /** The empty places of an open caption, behind `N empty` or showing. */
      readonly empty?: { readonly count: number; readonly shown: boolean };
    })
  | (Folding & {
      readonly kind: "group";
      readonly parent?: string;
      /** The letter in place of an icon. */
      readonly letter: string;
    })
  | {
      readonly kind: "place";
      readonly id: string;
      readonly parent?: string;
      /** What it opens: two rows may open one. */
      readonly address: string;
      readonly label: string;
      /** What narrows it, quieter. */
      readonly detail?: string;
      /** Its icon, or the letter that stands for what has none of its own. */
      readonly icon: LucideIcon | string;
      /** What types it in quick access, shown under the pointer: `:po`. */
      readonly hint?: string;
      readonly numbers?: PlaceRowNumbers;
    };

const parentOf = (row: PlaceRow) => ("parent" in row ? row.parent : undefined);

const idsOf = (rows: readonly PlaceRow[]) => rows.map(({ id }) => id);

/** The row the person left the cursor at, among the rows as they stood while it was one of them. */
interface Cursor {
  readonly id: string;
  readonly among: readonly string[];
}

/** Where the cursor is: at its row, or, while that is gone, at the one in its place, the next that stood after it or else the last before. */
function cursorAt(rows: readonly PlaceRow[], { id, among }: Cursor): number {
  const shown = idsOf(rows);
  const was = among.indexOf(id);
  const nearest = [...among.slice(was), ...among.slice(0, was).reverse()];
  const near = nearest.find((each) => shown.includes(each));
  return near === undefined ? 0 : shown.indexOf(near);
}

/**
 * One list of places under captions, with no indent and no lines: a caption or
 * a group folds its rows, and shows its chevron only under the pointer or once
 * it is folded. A click opens a place, a double click keeps what it opened.
 * The list commands move through it while it has the focus. It is one tab
 * stop, and the button of the caption that has the cursor the next.
 */
export function PlaceList({
  label,
  rows,
  active,
  onOpen,
  onToggle,
  onToggleEmpty,
  register,
  children,
}: {
  label: string;
  rows: readonly PlaceRow[];
  /** The address of what is open elsewhere, such as the active editor: every place that opens it shows as active. */
  active?: string;
  onOpen: (address: string, keep: boolean) => void;
  onToggle: (id: string) => void;
  onToggleEmpty: (id: string) => void;
  register?: (element: HTMLElement, controller: ListController) => () => void;
  /** After the rows, such as why there are no more. */
  children?: ReactNode;
}) {
  const ids = useId();
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [cursor, setCursor] = useState<Cursor>();
  const opens = (row: PlaceRow | undefined) =>
    row?.kind === "place" && row.address === active;
  const at = cursor
    ? cursorAt(rows, cursor)
    : Math.max(rows.findIndex(opens), 0);
  const current = rows[at];
  if (cursor && current?.id === cursor.id) {
    const among = idsOf(rows);
    if (among.join() !== cursor.among.join())
      setCursor({ id: cursor.id, among });
  }
  const rowId = (index: number) => `${ids}-${String(index)}`;

  // Of two rows that open the active place, the one with the cursor, so a
  // click does not scroll to the other.
  const activeAt = opens(current) ? at : rows.findIndex(opens);
  useScrolledTo(active, activeAt < 0 ? undefined : rowId(activeAt));

  const moveTo = (index: number) => {
    const row = rows[index];
    if (!row) return;
    setCursor({ id: row.id, among: idsOf(rows) });
    scrollTo(rowId(index));
  };
  const latest = useRef({ rows, at, moveTo, onOpen, onToggle });
  useEffect(() => {
    latest.current = { rows, at, moveTo, onOpen, onToggle };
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
        if (!target) return;
        if (target.kind === "place") {
          latest.current.onOpen(target.address, false);
        } else latest.current.onToggle(target.id);
      },
      collapse() {
        const target = row();
        if (!target) return;
        if (target.kind !== "place" && target.open) {
          latest.current.onToggle(target.id);
          return;
        }
        const parent = parentOf(target);
        latest.current.moveTo(
          latest.current.rows.findIndex(({ id }) => id === parent),
        );
      },
      expand() {
        const target = row();
        if (!target || target.kind === "place") return;
        const { rows: shown, at: index } = latest.current;
        const next = shown[index + 1];
        if (!target.open) latest.current.onToggle(target.id);
        else if (next && parentOf(next) === target.id)
          latest.current.moveTo(index + 1);
      },
    };
  }, []);

  useEffect(() => {
    if (!element || !register) return;
    return register(element, controller);
  }, [element, register, controller]);

  const levels = new Map<string, number>();
  for (const row of rows) {
    const parent = parentOf(row);
    levels.set(
      row.id,
      parent === undefined ? 1 : (levels.get(parent) ?? 0) + 1,
    );
  }

  return (
    <div className="h-full overflow-auto pt-1 pb-3 [scrollbar-width:thin]">
      <div
        ref={setElement}
        role="tree"
        tabIndex={0}
        aria-label={label}
        aria-activedescendant={current ? rowId(at) : undefined}
        className="group/tree outline-none"
      >
        {rows.map((row, index) => (
          <PlaceItem
            key={row.id}
            id={rowId(index)}
            row={row}
            level={levels.get(row.id) ?? 1}
            after={rows[index - 1]?.kind}
            active={opens(row)}
            cursor={index === at}
            onClick={() => {
              moveTo(index);
              if (row.kind === "place") onOpen(row.address, false);
              else onToggle(row.id);
            }}
            onDoubleClick={() => {
              if (row.kind === "place") onOpen(row.address, true);
            }}
            onToggleEmpty={() => {
              onToggleEmpty(row.id);
            }}
          />
        ))}
      </div>
      {children}
    </div>
  );
}

/**
 * Scrolls the row of `what` into view when `what` changes, or once it first
 * has a row: numbers come in all the time and move rows about, and that alone
 * scrolls nothing.
 */
function useScrolledTo(what: string | undefined, id: string | undefined) {
  const last = useRef<string>(undefined);
  useEffect(() => {
    if (last.current === what || (what !== undefined && id === undefined)) {
      return;
    }
    last.current = what;
    if (id !== undefined) scrollTo(id);
  }, [what, id]);
}

function scrollTo(id: string) {
  document.getElementById(id)?.scrollIntoView({ block: "nearest" });
}

function PlaceItem({
  id,
  row,
  level,
  after,
  active,
  cursor,
  onClick,
  onDoubleClick,
  onToggleEmpty,
}: {
  id: string;
  row: PlaceRow;
  level: number;
  /** The kind of the row above. */
  after: PlaceRow["kind"] | undefined;
  active: boolean;
  cursor: boolean;
  onClick: () => void;
  onDoubleClick: () => void;
  onToggleEmpty: () => void;
}) {
  const caption = row.kind === "caption";
  return (
    <div
      id={id}
      role="treeitem"
      aria-level={level}
      aria-expanded={row.kind === "place" ? undefined : row.open}
      aria-selected={active}
      onClick={onClick}
      onDoubleClick={onDoubleClick}
      className={cn(
        "group/place relative isolate flex items-center pr-3.5 pl-3 select-none before:absolute before:inset-x-1.5 before:inset-y-0 before:-z-10 before:rounded-md",
        caption
          ? cn(
              "h-6 pl-3.5 text-2xs font-semibold text-support hover:text-content",
              after === "caption" ? "mt-0.5" : "mt-2.5",
            )
          : "h-[26px] gap-2 text-body",
        active
          ? "font-semibold text-strong before:bg-selected-unfocused"
          : !caption && "hover:before:bg-row-hover",
        cursor &&
          "group-focus/tree:before:bg-selected group-focus/tree:hover:before:bg-selected",
      )}
    >
      {row.kind !== "caption" && (
        <span
          aria-hidden
          className={cn(
            "flex size-4 shrink-0 items-center justify-center",
            active ? "text-content" : "text-support",
          )}
        >
          <Mark mark={row.kind === "group" ? row.letter : row.icon} />
        </span>
      )}
      <span className="min-w-0 truncate">
        {row.label}
        {row.kind === "place" && row.detail !== undefined && (
          <>
            {" "}
            <span className="ml-0.5 text-xs font-normal text-support">
              {row.detail}
            </span>
          </>
        )}
      </span>{" "}
      {row.kind !== "place" && (
        <ChevronRight
          aria-hidden
          className={cn(
            "ml-0.5 size-3 shrink-0 text-quiet",
            row.open && "rotate-90 opacity-0 group-hover/place:opacity-100",
          )}
        />
      )}
      {/* The hint shows whole or not at all: where the row has no room it wraps onto a line that is clipped. */}
      <span
        aria-hidden
        className="flex h-4 min-w-0 flex-1 flex-wrap justify-end overflow-hidden"
      >
        {row.kind === "place" && row.hint !== undefined && (
          <>
            <span className="h-4 w-1 shrink-0" />
            <span className="font-mono text-2xs whitespace-nowrap text-quiet opacity-0 group-hover/place:opacity-100">
              {row.hint}
            </span>
          </>
        )}
      </span>
      <Trailing row={row} cursor={cursor} onToggleEmpty={onToggleEmpty} />
    </div>
  );
}

function Mark({ mark: Icon }: { mark: LucideIcon | string }) {
  return typeof Icon === "string" ? (
    <span className="flex size-[15px] items-center justify-center rounded-xs text-[9px] leading-[15px] font-semibold shadow-[inset_0_0_0_1px_var(--quiet)]">
      {Icon}
    </span>
  ) : (
    <Icon className="size-4" />
  );
}

/** What ends a row: its numbers, or an open caption's empty places. */
function Trailing({
  row,
  cursor,
  onToggleEmpty,
}: {
  row: PlaceRow;
  cursor: boolean;
  onToggleEmpty: () => void;
}) {
  if (row.kind === "place" || !row.open) {
    return row.numbers && <Numbers {...row.numbers} />;
  }
  if (row.kind !== "caption" || !row.empty) return null;
  return (
    <EmptyPlaces {...row.empty} cursor={cursor} onToggle={onToggleEmpty} />
  );
}

/** Shows and hides a caption's empty places. It is reached by Tab from its caption alone, so that the list has no tab stop a caption. */
function EmptyPlaces({
  count,
  shown,
  cursor,
  onToggle,
}: {
  count: number;
  shown: boolean;
  cursor: boolean;
  onToggle: () => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const button = ref.current;
    return () => {
      // It goes once no place is empty, and the browser would drop its focus to the page.
      if (button && button === document.activeElement)
        button.closest<HTMLElement>("[role=tree]")?.focus();
    };
  }, []);
  return (
    <button
      ref={ref}
      type="button"
      tabIndex={cursor ? 0 : -1}
      onClick={(event) => {
        event.stopPropagation();
        onToggle();
      }}
      onKeyDown={(event) => {
        // Enter and Space press this button, not the row under the cursor.
        if (event.key === "Enter" || event.key === " ") event.stopPropagation();
      }}
      className="-mr-1 shrink-0 rounded-xs px-1 font-normal text-quiet outline-none hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)]"
    >
      {shown ? "Hide empty" : `${String(count)} empty`}
    </button>
  );
}

function Numbers({ marked, total, stale }: PlaceRowNumbers) {
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-2 text-xs font-normal transition-opacity",
        stale && "opacity-50 delay-500",
      )}
    >
      {marked && (
        <span className="inline-flex items-center gap-1 text-support">
          <StatusDot tone={marked.tone} />
          <Count value={marked.count} tone={marked.tone} />{" "}
          <span className="sr-only">{marked.word}</span>
        </span>
      )}{" "}
      {total !== undefined && (
        <Count value={total} tone={total === 0 ? "quiet" : "idle"} />
      )}
    </span>
  );
}
