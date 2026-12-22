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
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { FOOT_ROW, ROW_BUTTON } from "./rowButton";
import { useHandOnFocus } from "./useHandOnFocus";

/** Where it stands: a row of the side bar's foot, or at the end of the window's top row in words or as an icon. */
type Look = "row" | "words" | "icon";

/**
 * What waits for the person, while anything does (ARCHITECTURE 4.1): the first
 * thing in its own words, or as its icon, and how many more. Alone it does what
 * there is to do about it; else, and where that ends something or takes more
 * words, it opens the menu of all of them. As a `copy` it is only the look of
 * it, to be measured.
 */
export function WaitsButton({
  look,
  copy = false,
}: {
  look: Look;
  copy?: boolean;
}) {
  const { waits } = useWorkbench();
  useChanges(waits.changes);
  const returnFocus = useReturnFocus(waits.open);
  const { list } = waits;
  const [first, ...more] = list;
  if (!first) return null;
  const inFoot = look === "row";
  const folded = look === "icon";
  const { box, live } = inFoot ? FOOT_ROW : ROW_BUTTON;
  const face = (
    <>
      <WaitIcon
        wait={first}
        named={folded}
        className={cn(inFoot && "size-4")}
      />
      {!folded && (
        <span
          className={
            inFoot
              ? "line-clamp-2 min-w-0 flex-1 wrap-anywhere"
              : "max-w-72 truncate"
          }
        >
          {first.text}
        </span>
      )}
      {more.length > 0 && (
        <>
          {" "}
          <span className="text-support tabular-nums">+{more.length}</span>
        </>
      )}
    </>
  );
  if (copy) return <span className={box}>{face}</span>;
  const side = inFoot ? "top" : "bottom";
  const lines = tooltipOf(list, folded);
  const menu = opensMenu(list);
  const { action } = first;
  if (!menu && !action) {
    return (
      <Told lines={lines} side={side}>
        <span className={cn(box, "text-content")}>{face}</span>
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
        <Told lines={lines} side={side}>
          <PopoverTrigger asChild>
            <button
              type="button"
              {...(!menu && {
                "aria-haspopup": undefined,
                "aria-expanded": action?.expanded,
              })}
              className={cn(box, live, "text-content")}
            >
              {face}
            </button>
          </PopoverTrigger>
        </Told>
        <PopoverContent
          aria-label="Waiting"
          side={side}
          align={inFoot ? "start" : "end"}
          className="max-h-(--radix-popover-content-available-height) w-96 overflow-y-auto p-1.5 text-xs"
          onCloseAutoFocus={returnFocus}
        >
          <WaitRows list={list} />
        </PopoverContent>
      </Popover>
    </Held>
  );
}

/** What the tooltip adds to the words: nothing while what they opened stands right by them, where it would cover it. */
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
  side,
  children,
}: {
  lines: readonly string[];
  side: "top" | "bottom";
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      {lines.length > 0 && (
        <TooltipContent side={side} className="wrap-anywhere">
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
