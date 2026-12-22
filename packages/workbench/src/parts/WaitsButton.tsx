import { useLayoutEffect, useRef, type ReactNode } from "react";
import {
  Button,
  cn,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useChanges, useReturnFocus, useWorkbench } from "../react";
import { opensMenu, type Wait } from "../waits/service";
import { BAR_BUTTON, BAR_BUTTON_LIVE } from "./barButton";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { useHandOnFocus } from "./useHandOnFocus";

/**
 * What waits for the person, at the title bar's right end while anything does
 * (ARCHITECTURE 4.1): the first thing in its own words, or folded to its icon,
 * and how many more. Alone it does what there is to do about it; else, and
 * where that ends something or takes more words, it opens the menu of all of
 * them. As a `copy` it is what the bar measures.
 */
export function WaitsButton({
  folded,
  copy = false,
}: {
  folded: boolean;
  copy?: boolean;
}) {
  const { waits } = useWorkbench();
  useChanges(waits.changes);
  const returnFocus = useReturnFocus(waits.open);
  const { list } = waits;
  const [first, ...more] = list;
  if (!first) return null;
  const face = (
    <>
      <WaitIcon wait={first} named={folded} />
      {!folded && <span className="max-w-72 truncate">{first.text}</span>}
      {more.length > 0 && (
        <>
          {" "}
          <span className="text-support tabular-nums">+{more.length}</span>
        </>
      )}
    </>
  );
  if (copy) return <span className={BAR_BUTTON}>{face}</span>;
  const lines = tooltipOf(list, folded);
  const menu = opensMenu(list);
  const { action } = first;
  if (!menu && !action) {
    return (
      <Told lines={lines}>
        <span className={cn(BAR_BUTTON, "text-content")}>{face}</span>
      </Told>
    );
  }
  // One button whether it opens the menu or does the one act, so that it keeps
  // the focus as more comes to wait and as it goes.
  return (
    <Held>
      <Popover
        open={waits.open}
        onOpenChange={(open) => {
          if (menu) waits.show(open);
          else action?.run();
        }}
      >
        <Told lines={lines}>
          <PopoverTrigger asChild>
            <button
              type="button"
              {...(!menu && {
                "aria-haspopup": undefined,
                "aria-expanded": action?.expanded,
              })}
              className={cn(BAR_BUTTON, BAR_BUTTON_LIVE, "text-content")}
            >
              {face}
            </button>
          </PopoverTrigger>
        </Told>
        <PopoverContent
          aria-label="Waiting"
          align="end"
          className="max-h-(--radix-popover-content-available-height) w-96 overflow-y-auto p-1.5 text-xs"
          onCloseAutoFocus={returnFocus}
        >
          <WaitRows list={list} />
        </PopoverContent>
      </Popover>
    </Held>
  );
}

/** What the tooltip adds to the words: nothing while what they opened hangs right under them, where it would cover it. */
function tooltipOf(list: readonly Wait[], folded: boolean): readonly string[] {
  if (list.some(({ action }) => action?.expanded)) return [];
  const [first, second] = list;
  if (second) return list.map(({ text }) => text);
  if (first?.tooltip !== undefined) return [first.tooltip];
  return folded && first ? [first.text] : [];
}

/** The button's place while there is anything to do about what waits: the focus it holds as that goes moves to the editor. */
function Held({ children }: { children: ReactNode }) {
  const ref = useHandOnFocus<HTMLSpanElement>();
  return <span ref={ref}>{children}</span>;
}

function Told({
  lines,
  children,
}: {
  lines: readonly string[];
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      {lines.length > 0 && (
        <TooltipContent className="wrap-anywhere">
          {lines.map((line, index) => (
            <p key={index}>{line}</p>
          ))}
        </TooltipContent>
      )}
    </Tooltip>
  );
}

function WaitIcon({
  wait: { icon: Icon, spin, text },
  named = false,
  className,
}: {
  wait: Wait;
  named?: boolean;
  className?: string;
}) {
  return (
    <Icon
      {...(named
        ? { role: "img", "aria-label": text }
        : { "aria-hidden": true })}
      className={cn(
        "size-3.5 shrink-0 text-support",
        spin && "animate-spin",
        className,
      )}
    />
  );
}

function WaitRows({ list }: { list: readonly Wait[] }) {
  const ref = useRef<HTMLUListElement>(null);
  // A button that ends what waits goes with it, and the focus it held falls to
  // the page, where no key does anything.
  useLayoutEffect(() => {
    if (document.activeElement === document.body) ref.current?.focus();
  }, [list]);
  return (
    <ul ref={ref} tabIndex={-1} className="outline-none">
      {list.map((wait) => (
        <WaitRow key={wait.id} wait={wait} />
      ))}
    </ul>
  );
}

function WaitRow({ wait }: { wait: Wait }) {
  const { waits } = useWorkbench();
  const { action, content, text } = wait;
  return (
    <li className="flex gap-2 border-border-subtle px-2 py-2 not-last:border-b">
      <WaitIcon wait={wait} className="mt-px" />
      <div className="min-w-0 flex-1">
        {content ? (
          <PanelBoundary
            label={text}
            fallback={(crash) => <PartCrash crash={crash} />}
          >
            {content}
          </PanelBoundary>
        ) : (
          <div className="flex items-start justify-between gap-3">
            <p className="min-w-0 wrap-anywhere text-pretty text-content">
              {text}
            </p>
            {action && (
              <Button
                size="sm"
                variant="ghost"
                className="-my-1 -mr-1 shrink-0"
                onClick={() => {
                  waits.show(false);
                  action.run();
                }}
              >
                {action.label}
              </Button>
            )}
          </div>
        )}
      </div>
    </li>
  );
}
