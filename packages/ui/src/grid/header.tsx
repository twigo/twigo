import { useId, useState } from "react";
import { ArrowDown, ArrowUp, Check, Info, Minus } from "lucide-react";
import { Tooltip, TooltipContent, TooltipTrigger } from "../components/tooltip";
import { cn } from "../lib/cn";
import type { GridColumn, GridSort } from "./types";

import { MIN_WIDTH } from "./fit";

const CELL =
  "h-full border-r border-transparent group-hover/header:border-border-subtle";
const CELL_FREE = `${CELL} relative`;
const CELL_HELD = `${CELL} sticky z-20 bg-inherit`;

/**
 * A column's header: a click sorts by it, a second click reverses; its
 * right edge drags to resize, and a double click there fits the column
 * to what it shows. Where the owner does not sort it is its title alone, and
 * where the owner keeps no widths it has no edge to drag.
 */
export function HeaderCell({
  column,
  width,
  sort,
  onSort,
  onResize,
  onFit,
  held,
}: {
  column: GridColumn;
  width: number;
  sort: GridSort | null;
  onSort: ((sort: GridSort) => void) | undefined;
  onResize: ((width: number) => void) | undefined;
  onFit: () => void;
  /**
   * Stays at this distance from the grid's left edge while the grid scrolls
   * sideways, over every column's resize edge, which sits at `z-10`.
   */
  held?: number;
}) {
  const title = useId();
  const noteId = useId();
  const [noting, setNoting] = useState(false);
  const active = sort?.column === column.id;
  const Arrow = active && sort.descending ? ArrowDown : ArrowUp;
  const end = column.align === "end";
  const { note } = column;
  const words = (
    <>
      <span id={title} data-fit-header={column.id} className="truncate">
        {column.title}
      </span>
      {active && <Arrow aria-hidden className="size-3 shrink-0" />}
      {note && <Info aria-hidden className="size-3 shrink-0 text-quiet" />}
    </>
  );
  const box = cn(
    "flex h-full w-full items-center gap-1 px-2 text-left",
    end && "flex-row-reverse text-right",
    active && "text-content",
  );
  const head = onSort ? (
    <button
      type="button"
      onClick={() => {
        onSort({
          column: column.id,
          descending: active ? !sort.descending : column.descendFirst === true,
        });
      }}
      className={cn(
        box,
        "outline-none hover:text-content focus-visible:shadow-[inset_var(--focus-ring)]",
      )}
    >
      {words}
    </button>
  ) : (
    <div className={box}>{words}</div>
  );
  return (
    <div
      role="columnheader"
      aria-sort={
        onSort &&
        (active ? (sort.descending ? "descending" : "ascending") : "none")
      }
      // Its content would add the resize edge's label to its name.
      aria-labelledby={title}
      aria-describedby={note ? noteId : undefined}
      style={held === undefined ? undefined : { left: held }}
      className={held === undefined ? CELL_FREE : CELL_HELD}
    >
      <Tooltip open={note !== undefined && noting} onOpenChange={setNoting}>
        <TooltipTrigger asChild>{head}</TooltipTrigger>
        {note && <TooltipContent>{note}</TooltipContent>}
      </Tooltip>
      {note && (
        <span id={noteId} className="sr-only">
          {note}
        </span>
      )}
      {onResize && (
        <span
          role="separator"
          aria-orientation="vertical"
          aria-label={`Resize ${column.title}`}
          onDoubleClick={onFit}
          onPointerDown={(event) => {
            if (event.detail > 1) return;
            event.preventDefault();
            const start = event.clientX;
            const target = event.currentTarget;
            // A growing column is wider on screen than its width.
            const from = Math.max(
              width,
              target.parentElement?.getBoundingClientRect().width ?? 0,
            );
            target.setPointerCapture(event.pointerId);
            const move = (next: PointerEvent) => {
              onResize(Math.max(MIN_WIDTH, from + next.clientX - start));
            };
            target.addEventListener("pointermove", move);
            target.addEventListener(
              "pointerup",
              () => {
                target.removeEventListener("pointermove", move);
              },
              { once: true },
            );
          }}
          className="absolute inset-y-0 -right-1.5 z-10 w-3 cursor-col-resize hover:bg-brand/30"
        />
      )}
    </div>
  );
}

/** A row's mark, or the header's, which clears every mark. */
export function MarkBox({
  checked,
  label,
  onToggle,
  partial = false,
}: {
  checked: boolean;
  label: string;
  onToggle: (shift: boolean) => void;
  partial?: boolean;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={partial ? "mixed" : checked}
      aria-label={label}
      onClick={(event) => {
        event.stopPropagation();
        onToggle(event.shiftKey);
      }}
      className={cn(
        "flex size-3.5 items-center justify-center rounded-sm outline-none focus-visible:shadow-[var(--focus-ring)]",
        checked || partial
          ? "bg-brand text-brand-foreground"
          : "shadow-[inset_0_0_0_1px_var(--input)]",
      )}
    >
      {partial ? (
        <Minus aria-hidden className="size-3" />
      ) : (
        checked && <Check aria-hidden className="size-3" />
      )}
    </button>
  );
}
