import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import {
  CircleAlert,
  CircleCheck,
  Info,
  TriangleAlert,
  X,
  type LucideIcon,
} from "lucide-react";
import { Toaster as SonnerToaster, toast } from "sonner";
import { cn } from "../lib/cn";
import { Button } from "./button";
import { Kbd } from "./kbd";

export type Tone = "success" | "error" | "warning" | "info";

const TONE: Readonly<
  Record<Tone, { icon: LucideIcon; text: string; rule: string }>
> = {
  success: { icon: CircleCheck, text: "text-ok", rule: "bg-ok" },
  error: { icon: CircleAlert, text: "text-error", rule: "bg-error" },
  warning: { icon: TriangleAlert, text: "text-warn", rule: "bg-warn" },
  info: {
    icon: Info,
    text: "text-support",
    rule: "bg-support/40",
  },
};

export interface ToastAction {
  label: string;
  run: () => void;
}

interface ToastProps {
  id: string | number;
  tone: Tone;
  message: ReactNode;
  action: ToastAction | undefined;
  more?: readonly ToastAction[];
  tile?: ReactNode;
}

/** What a toast leads with when it speaks about something that is not the app's own, in the icon's column. */
function Lead({ tile }: { tile: ReactNode }) {
  return tile ? (
    <span className="flex h-5 shrink-0 items-center">{tile}</span>
  ) : null;
}

/**
 * A toast is a popover surface with the tone as its icon and a thin rule,
 * not a filled box (ARCHITECTURE 4.9).
 */
export function Toast({
  id,
  tone,
  message,
  action,
  more = [],
  tile,
}: ToastProps) {
  const { icon: Icon, text, rule } = TONE[tone];
  const actions = action === undefined ? [] : [action, ...more];
  return (
    <div
      role={tone === "error" || tone === "warning" ? "alert" : "status"}
      className="relative flex w-[var(--width)] items-start gap-2 overflow-hidden rounded-lg border border-border bg-popover/90 py-2 pr-2 pl-3.5 font-sans text-xs shadow-lg backdrop-blur-xl"
    >
      <span className={cn("absolute inset-y-0 left-0 w-0.5", rule)} />
      <Lead tile={tile} />
      <span className="flex h-5 shrink-0 items-center">
        <Icon aria-hidden className={cn("size-3.5", text)} />
      </span>
      <span className="grid min-w-0 flex-1 grid-cols-[minmax(0,1fr)] justify-items-start gap-1 leading-5">
        <span className="max-h-[40vh] overflow-y-auto scroll-shade wrap-anywhere text-content">
          {message}
        </span>
        {actions.length > 0 && (
          <span className="-ml-1.5 flex flex-wrap gap-x-1">
            {actions.map(({ label, run }) => (
              <button
                key={label}
                type="button"
                onClick={() => {
                  run();
                  toast.dismiss(id);
                }}
                className="rounded-sm px-1.5 py-0.5 font-medium text-brand transition-colors hover:bg-brand/10 focus-visible:shadow-[var(--focus-ring)] focus-visible:outline-none"
              >
                {label}
              </button>
            ))}
          </span>
        )}
      </span>
      <button
        type="button"
        aria-label="Dismiss"
        onClick={() => toast.dismiss(id)}
        className="flex size-5 shrink-0 items-center justify-center rounded-sm text-support transition-colors hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)] focus-visible:outline-none"
      >
        <X className="size-3.5" />
      </button>
    </div>
  );
}

export interface CountdownToastProps {
  tile?: ReactNode;
  icon: LucideIcon;
  message: ReactNode;
  /** Says what happens when, from the seconds left: `dev · sends in 4 s`. */
  detail: (seconds: number) => ReactNode;
  /** When it ends, in milliseconds since the epoch. */
  until: number;
  /** How long it counts in all, which its bar shows. */
  seconds: number;
  /** Its one button: Cancel of a send, Undo of what ran, with the keys that do the same, which `shortcut` says in `aria-keyshortcuts`' syntax. */
  action: { label: string; keys?: string; shortcut?: string; run: () => void };
}

/**
 * Something that lasts its seconds, as Headlamp holds a delete
 * (ARCHITECTURE 6.4): a send that happens once they run out unless
 * cancelled, or an undo that lasts as long. A bar runs down under it, and
 * its owner, not the toast, keeps the time.
 */
export function CountdownToast({
  tile,
  icon: Icon,
  message,
  detail,
  until,
  seconds,
  action,
}: CountdownToastProps) {
  const [shown, setShown] = useState(() => secondsLeft(until));
  useEffect(() => {
    const tick = setInterval(() => {
      setShown(secondsLeft(until));
    }, 250);
    return () => {
      clearInterval(tick);
    };
  }, [until]);
  // Set once: a new duration mid-way would make the bar jump.
  const [bar] = useState(() => {
    const remaining = Math.max(0, until - Date.now());
    return {
      "--countdown-from": remaining / (seconds * 1000),
      animationDuration: `${remaining}ms`,
    } as CSSProperties;
  });
  return (
    <div
      role="status"
      className="relative flex w-[var(--width)] items-start gap-2 overflow-hidden rounded-lg border border-border bg-popover/90 py-2 pr-2 pl-3 font-sans text-xs shadow-lg backdrop-blur-xl"
    >
      <Lead tile={tile} />
      <span className="flex h-5 shrink-0 items-center">
        <Icon aria-hidden className="size-3.5 text-support" />
      </span>
      <span className="grid min-w-0 flex-1 grid-cols-[minmax(0,1fr)] gap-0.5 leading-5">
        <span className="break-words text-content">{message}</span>
        <span className="flex items-center justify-between gap-2">
          <span className="min-w-0 text-2xs text-support">{detail(shown)}</span>
          <button
            type="button"
            aria-keyshortcuts={action.shortcut}
            onClick={action.run}
            className="flex h-6 shrink-0 items-center gap-1.5 rounded-md px-2 font-medium text-content shadow-[inset_0_0_0_1px_var(--border)] transition-colors hover:bg-accent focus-visible:shadow-[var(--focus-ring)] focus-visible:outline-none"
          >
            {action.label}
            {action.keys && (
              <Kbd aria-hidden className="rounded-[3px]">
                {action.keys}
              </Kbd>
            )}
          </button>
        </span>
      </span>
      <span
        aria-hidden
        className="absolute inset-x-0 bottom-0 h-0.5 origin-left animate-countdown bg-brand-fill"
        style={bar}
      />
    </div>
  );
}

export interface ChoiceToastProps {
  tile?: ReactNode;
  icon: LucideIcon;
  message: ReactNode;
  detail?: ReactNode;
  /** The choices as buttons, the first of them the one to take. */
  choices: readonly { label: string; run: () => void }[];
  /** While an answer is on its way, which the buttons wait for. */
  busy?: boolean;
}

/**
 * Something that waits for an answer: what came and the buttons to answer
 * it with. It has no close of its own, since closing it would answer
 * nothing.
 */
export function ChoiceToast({
  tile,
  icon: Icon,
  message,
  detail,
  choices,
  busy = false,
}: ChoiceToastProps) {
  return (
    <div
      role="status"
      className="relative flex w-[var(--width)] items-start gap-2 overflow-hidden rounded-lg border border-border bg-popover/90 py-2 pr-2 pl-3 font-sans text-xs shadow-lg backdrop-blur-xl"
    >
      <Lead tile={tile} />
      <span className="flex h-5 shrink-0 items-center">
        <Icon aria-hidden className="size-3.5 text-support" />
      </span>
      <span className="grid min-w-0 flex-1 grid-cols-[minmax(0,1fr)] gap-1.5 leading-5">
        <span className="break-words text-content">{message}</span>
        {detail}
        <span className="flex flex-wrap gap-1.5">
          {choices.map(({ label, run }, index) => (
            <Button
              key={label}
              size="sm"
              variant={index === 0 ? "brand" : "outline"}
              disabled={busy}
              onClick={run}
              className="h-auto min-h-6.5 max-w-full py-1 text-left whitespace-normal wrap-anywhere"
            >
              {label}
            </Button>
          ))}
        </span>
      </span>
    </div>
  );
}

function secondsLeft(until: number): number {
  return Math.max(0, Math.ceil((until - Date.now()) / 1000));
}

/**
 * Sonner's CSS for a window of 600 px or less spreads the list across it from
 * `--mobile-offset-left` and gives each toast the rest of its width, which
 * puts a card over the whole side bar. An inline style wins over it, so the
 * list keeps its own width at its right offset, as in a wider window.
 */
/** Under a dialog's z-50, where sonner's own sits over it and its buttons. */
const LIST = {
  "--width": "356px",
  width: "var(--width)",
  left: "auto",
  zIndex: 40,
} as CSSProperties;
const TOAST = { width: "var(--width)" };
const GAP = 6;
/** The air between the front toast and the window's lower and right edges. */
const AIR = 12;
/**
 * While the stack is closed sonner caps a toast behind the front one to the
 * front's height, and hides the children of its own styled toasts only
 * (`data-styled`, which a custom toast is not), so a taller card would hang
 * out of the cap over what is under the stack, and a pointer there would
 * open and close the stack. The box is clipped and the content of the card
 * is hidden, `visibility` too, which takes its buttons out of the tab order
 * and the accessibility tree; the card's own edge stays above the front
 * toast, as a styled toast's does. A toast past the ones that show, which
 * sonner draws at no opacity even while the stack is open, is hidden whole,
 * so neither it nor its buttons take the focus. A toast that takes the
 * focus shows the app's focus ring, as sonner's own barely shows in dark.
 */
const BEHIND = [
  "data-[front=false]:data-[expanded=false]:overflow-hidden",
  "data-[front=false]:data-[expanded=false]:[&_[data-title]>*>*]:opacity-0",
  "data-[front=false]:data-[expanded=false]:[&_[data-title]>*>*]:invisible",
  "data-[visible=false]:invisible",
  "focus-visible:outline-none focus-visible:shadow-[var(--focus-ring)]",
].join(" ");

/**
 * The height of the toasts that show, spread as sonner spreads them while
 * the pointer is over them: each at its own height, a gap between. Sonner
 * keeps a toast's own height in `--initial-height`; a toast behind the
 * front one is shorter while the stack is closed.
 */
function spreadHeight(section: HTMLElement): number {
  const heights = [
    ...section.querySelectorAll<HTMLElement>(
      '[data-sonner-toast][data-visible="true"][data-removed="false"]',
    ),
  ].map(
    (toast) =>
      Number.parseFloat(toast.style.getPropertyValue("--initial-height")) || 0,
  );
  return (
    heights.reduce((sum, height) => sum + height, 0) +
    GAP * Math.max(0, heights.length - 1)
  );
}

function useSpreadHeight() {
  const section = useRef<HTMLElement>(null);
  const [height, setHeight] = useState(0);
  useLayoutEffect(() => {
    const element = section.current;
    if (!element) return;
    const measure = () => {
      setHeight(spreadHeight(element));
    };
    measure();
    const observer = new MutationObserver(measure);
    observer.observe(element, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["style", "data-visible", "data-removed"],
    });
    return () => {
      observer.disconnect();
    };
  }, []);
  return { section, height };
}

/**
 * `clearance` is the height of what the window shows at its lower edge that
 * the toasts must not cover, and `ceiling` the height of what it shows under
 * its top that they must not reach. The toasts sit above the clearance while
 * they fit there, spread by a hover, else as low as it takes to keep them
 * whole under the ceiling, but never below the window's edge: a stack taller
 * than the window lets its top go past the ceiling, and the front toast
 * stays in the window. A window of 600 px or less, where sonner takes other
 * offsets, gets the same ones.
 */
export function Toaster({
  clearance = 0,
  ceiling = 0,
}: {
  clearance?: number;
  ceiling?: number;
}) {
  const { section, height } = useSpreadHeight();
  const bottom = `max(${String(AIR)}px, min(${String(AIR + clearance)}px, calc(100dvh - ${String(ceiling + 8 + height)}px)))`;
  const offset = { bottom, right: AIR };
  return (
    <SonnerToaster
      ref={section}
      position="bottom-right"
      visibleToasts={3}
      gap={GAP}
      offset={offset}
      mobileOffset={offset}
      style={LIST}
      toastOptions={{ className: BEHIND, style: TOAST }}
      containerAriaLabel="Notifications"
    />
  );
}
