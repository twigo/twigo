import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Check, Copy, type LucideIcon } from "lucide-react";
import { cn } from "../lib/cn";
import { Button } from "./button";
import { Callout } from "./callout";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "./dialog";
import { Kbd } from "./kbd";

/** Objects that one thing happens to: `With it go`. */
export interface ConfirmList {
  readonly title: string;
  readonly items: readonly {
    readonly key: string;
    /** `ReplicaSet`, quieter before the name. */
    readonly kind: string;
    readonly name: string;
    /** Its namespace, quiet at the end. */
    readonly detail?: string;
  }[];
}

/** A way to go ahead, named by its action, never Yes or OK. */
export interface ConfirmChoice {
  readonly label: string;
  readonly icon?: LucideIcon;
  /** Whether it destroys, which the button's colour says: the first choice's only. */
  readonly destructive?: boolean;
  /** Holds it back while what it would do is not on screen. */
  readonly disabled?: boolean;
  readonly onSelect: (typed: string | undefined) => void;
}

export interface ConfirmDialogProps {
  /** Says where it acts first: the context's type and name. */
  readonly badge?: ReactNode;
  /** A strip of this colour along the top, for a context whose mode wants to be seen. */
  readonly accent?: string;
  /** Names the cluster: `Delete pod web-1 from kind-a?` */
  readonly question: string;
  /** What is filled in and what it would do, between the question and what follows from it. */
  readonly lead?: ReactNode;
  /** What follows, a sentence each. */
  readonly consequences: readonly string[];
  /** The exact objects it acts on and those that follow, by what happens to them. */
  readonly lists?: readonly ConfirmList[];
  /** The command line that does the same, shown as code to copy. */
  readonly command?: string;
  /** An element in it marked `data-owns-escape`, such as an editor, keeps the Escape pressed inside it, which would cancel the dialog. */
  readonly children?: ReactNode;
  /** What the person types before a button works. */
  readonly typed?: string;
  /** Tells what is asked now from what the same dialog asked before: what was typed for that does not stand for this. */
  readonly asked?: number | undefined;
  readonly error?: ReactNode;
  /** `form` holds a form beside what it would do; `wide`, a diff. */
  readonly width?: "form" | "wide";
  readonly busy?: boolean;
  /** How long after it shows, and after the window gains the focus, the choices ignore activation, and while the window has none, so a click meant for what was there before, or the one that brings the window forward, cannot go ahead; declining never waits. */
  readonly guardMs?: number;
  /** Whether a click on the overlay cancels; false for a dialog that comes unbidden, where that click was meant for what lies behind. */
  readonly outsideCancels?: boolean;
  /** What it says is of values that are gone, so it is dimmed until the new words come. */
  readonly stale?: boolean;
  /** The ways to go ahead; the first is the primary one, which Enter in a text field takes. */
  readonly choices: readonly ConfirmChoice[];
  readonly cancel?: string;
  readonly onCancel: () => void;
  /** Where the focus goes when it closes; Radix returns it only to a trigger, which this has none. */
  readonly onCloseAutoFocus?: (event: Event) => void;
}

/**
 * Asks before a change that cannot be undone at once (ARCHITECTURE 6.4): the
 * question names the cluster, the dialog lists what follows and the
 * equivalent command, and a typed name holds the buttons back where the blast
 * radius or the mode asks for one. Focus starts on the button that declines,
 * or on the name's field. Enter in a text field takes the first choice, and in
 * a checkbox none.
 */
export function ConfirmDialog({
  badge,
  accent,
  question,
  lead,
  consequences,
  lists = [],
  command,
  children,
  typed,
  asked,
  error,
  width,
  busy = false,
  guardMs = 0,
  outsideCancels = true,
  stale = false,
  choices,
  cancel: declines = "Cancel",
  onCancel,
  onCloseAutoFocus,
}: ConfirmDialogProps) {
  const [answer, setAnswer] = useState({ asked, text: "" });
  const text = answer.asked === asked ? answer.text : "";
  const content = useRef<HTMLDivElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const field = useId();
  const ready = typed === undefined || text === typed;
  const [hold, setHold] = useState<object | undefined>(
    guardMs > 0 ? {} : undefined,
  );
  const held = hold !== undefined;
  useEffect(() => {
    if (hold === undefined) return;
    const timer = setTimeout(() => {
      setHold(undefined);
    }, guardMs);
    return () => {
      clearTimeout(timer);
    };
  }, [hold, guardMs]);
  useEffect(() => {
    if (guardMs === 0) return;
    const restart = () => {
      setHold({});
    };
    window.addEventListener("focus", restart);
    return () => {
      window.removeEventListener("focus", restart);
    };
  }, [guardMs]);
  // A disabled button cannot take the focus, and loses it, so while one
  // answer is on its way the focus rests on the dialog, where Tab cannot
  // leave it.
  const rest = useCallback(() => {
    (input.current ?? (busy ? content.current : cancel.current))?.focus();
  }, [busy]);
  useEffect(() => {
    const root = content.current;
    const active = document.activeElement;
    if (
      root &&
      (!root.contains(active) ||
        active === root ||
        (active instanceof HTMLButtonElement && active.disabled))
    ) {
      rest();
    }
  }, [rest]);
  const dimmed = stale && "opacity-50";
  const choose = (choice: ConfirmChoice | undefined) => {
    if (
      choice?.disabled !== true &&
      ready &&
      !busy &&
      !held &&
      (guardMs === 0 || document.hasFocus())
    )
      choice?.onSelect(typed === undefined ? undefined : text);
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
    >
      <DialogContent
        ref={content}
        className={cn(
          // Opaque, or the covers of its body's shades would show on it.
          "flex max-h-[calc(82%-24px)] flex-col overflow-hidden bg-popover",
          width === undefined
            ? "max-w-[480px]"
            : width === "form"
              ? "max-w-[760px]"
              : "max-w-[880px]",
        )}
        onEscapeKeyDown={(event) => {
          if (
            event.target instanceof Element &&
            event.target.closest("[data-owns-escape]")
          ) {
            event.preventDefault();
          }
        }}
        onPointerDownOutside={(event) => {
          if (!outsideCancels) event.preventDefault();
        }}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          rest();
        }}
        onCloseAutoFocus={onCloseAutoFocus}
      >
        {accent && (
          <div
            aria-hidden
            className="h-1 flex-none"
            style={{ background: accent }}
          />
        )}
        <form
          className="flex min-h-0 flex-col text-xs"
          onSubmit={(event) => {
            event.preventDefault();
            choose(choices[0]);
          }}
          onKeyDown={(event) => {
            // A browser submits a form on Enter in a checkbox too.
            if (
              event.key === "Enter" &&
              event.target instanceof HTMLInputElement &&
              event.target.type === "checkbox"
            )
              event.preventDefault();
          }}
        >
          {/* A pixel in from the dialog's edge, which its covers would hide. */}
          <div className="mx-px mt-px grid min-h-0 grid-cols-[minmax(0,1fr)] gap-3 scroll-shade overflow-y-auto px-[17px] pt-[15px] pb-1">
            {badge && <div className="flex items-center gap-2">{badge}</div>}
            <DialogTitle
              className={cn(
                "text-[15px] leading-[21px] font-semibold wrap-anywhere",
                dimmed,
              )}
            >
              {question}
            </DialogTitle>
            {lead}
            {consequences.length > 0 ? (
              <DialogDescription asChild>
                <ul className={cn("grid gap-1 text-support", dimmed)}>
                  {consequences.map((consequence) => (
                    <li key={consequence}>{consequence}</li>
                  ))}
                </ul>
              </DialogDescription>
            ) : (
              <DialogDescription className="sr-only">
                {question}
              </DialogDescription>
            )}
            {lists.map((list) => (
              <Listed key={list.title} list={list} className={dimmed} />
            ))}
            {command && <CommandLine command={command} className={dimmed} />}
            {children}
            {error !== undefined && (
              <div role="alert">
                <Callout tone="error" title={error} />
              </div>
            )}
          </div>
          {typed !== undefined && (
            <div className="grid flex-none gap-1.5 px-[18px] pt-3">
              <label htmlFor={field}>
                Type <span className="font-mono font-semibold">{typed}</span> to
                confirm
              </label>
              <input
                ref={input}
                id={field}
                value={text}
                autoComplete="off"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                onChange={(event) => {
                  setAnswer({ asked, text: event.target.value });
                }}
                className="h-7 rounded-md bg-well px-2 font-mono text-xs outline-none focus:shadow-[inset_0_0_0_1px_var(--ring)]"
              />
            </div>
          )}
          <div className="flex flex-none flex-wrap items-center justify-end gap-2 px-[18px] pt-3 pb-4">
            <Button
              ref={cancel}
              type="button"
              size="sm"
              variant="outline"
              disabled={busy}
              aria-keyshortcuts="Escape"
              onClick={onCancel}
            >
              {declines}
              <Kbd aria-hidden className="rounded-xs">
                esc
              </Kbd>
            </Button>
            {choices.map(
              ({ label, icon: Icon, destructive, disabled }, index) => (
                <Button
                  key={label}
                  type={index === 0 ? "submit" : "button"}
                  size="sm"
                  variant={
                    index > 0
                      ? "outline"
                      : destructive === true
                        ? "destructive"
                        : "default"
                  }
                  disabled={!ready || busy || disabled}
                  onClick={
                    index === 0
                      ? undefined
                      : () => {
                          choose(choices[index]);
                        }
                  }
                >
                  {Icon && <Icon aria-hidden />}
                  {label}
                </Button>
              ),
            )}
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** A list of objects under its title and count, scrolling past a few rows. */
function Listed({
  list,
  className,
}: {
  list: ConfirmList;
  className: string | false;
}) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className={cn("grid gap-1", className)}>
      <h3
        id={heading}
        className="flex items-center gap-1.5 text-2xs font-semibold text-support"
      >
        {list.title}
        <span className="font-normal tabular-nums text-quiet">
          {list.items.length.toLocaleString("en")}
        </span>
      </h3>
      <ul className="grid max-h-[132px] auto-rows-[22px] grid-cols-[fit-content(40%)_minmax(0,1fr)_fit-content(25%)] gap-x-2 overflow-y-auto rounded-lg px-2 py-1 shadow-[inset_0_0_0_1px_var(--border)]">
        {list.items.map((item) => (
          <li
            key={item.key}
            className="col-span-full grid grid-cols-subgrid items-center"
          >
            <span className="min-w-20 truncate text-quiet">{item.kind}</span>
            <span className="truncate">{item.name}</span>
            {item.detail && (
              <span className="truncate text-support">{item.detail}</span>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

/** A command line in code, with a button that copies it. */
function CommandLine({
  command,
  className,
}: {
  command: string;
  className: string | false;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <div
      className={cn(
        "flex items-start gap-1 rounded-lg bg-row-active py-1.5 pr-1 pl-2 font-mono text-2xs leading-[18px] text-support",
        className,
      )}
    >
      <code className="min-w-0 flex-1 whitespace-pre-wrap select-text">
        {command.split(" ").map((word, at) => (
          <Fragment key={at}>
            {at > 0 && " "}
            <span className="inline-block max-w-full wrap-anywhere">
              {word}
            </span>
          </Fragment>
        ))}
      </code>
      <Button
        type="button"
        size="icon-sm"
        variant="ghost"
        aria-label={copied ? "Copied" : "Copy command"}
        tooltip={copied ? "Copied" : "Copy command"}
        onClick={() => {
          void navigator.clipboard.writeText(command).then(() => {
            setCopied(true);
          });
        }}
      >
        {copied ? <Check aria-hidden /> : <Copy aria-hidden />}
      </Button>
    </div>
  );
}
