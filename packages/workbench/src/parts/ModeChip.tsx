import { useState, type ReactNode } from "react";
import { Lock, LockOpen, RotateCcw, ShieldAlert, Tag } from "lucide-react";
import type { ContextAccess, Environment, Mode } from "@twigo/protocol";
import {
  Button,
  cn,
  LinkButton,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Segmented,
  StatusDot,
  TonedText,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useWorkbench } from "../react";
import { contextInk } from "../spaces/colors";
import {
  RELOCK_CONTEXT,
  SET_CONTEXT_ENVIRONMENT,
  SET_CONTEXT_MODE,
  START_OVER_PROTECTION,
  UNLOCK_CONTEXT,
  type SetArgs,
} from "../spaces/modeCommands";
import {
  currentMode,
  describeAccess,
  ENVIRONMENTS,
  environmentLabel,
  MODES,
  modeHelp,
  modeLabel,
  unchangeable,
} from "../spaces/modes";
import { Countdown } from "./Countdown";
import {
  isNotable,
  saidOf,
  useChip,
  type ChipWords,
  type Trouble,
} from "./useChip";

const NO_TYPE = "none";
type TypeChoice = Environment | typeof NO_TYPE;

/** A line of words with no fill of their own, in a box of 24 px to point at. */
const CHIP =
  "relative isolate flex h-6 max-w-full items-center gap-1 px-1 text-2xs font-semibold whitespace-nowrap before:absolute before:inset-x-0 before:inset-y-1 before:-z-10 before:rounded-sm";
const LIVE =
  "outline-none hover:before:bg-row-hover focus-visible:before:shadow-[var(--focus-ring)]";

/** How much of its words the chip shows: all, those of a mode to notice and an icon for any other, or an icon. */
export type Words = "all" | "notable" | "none";

/**
 * The mode of the active context (ARCHITECTURE 6.4), in the context's colour,
 * as NN/g asks of a mode: say it where you are looking, which is by the
 * cluster's name. It opens what set it, and the choices the person has; a
 * context nobody marked has a quiet one. While the cluster is not reached it
 * says so in the mode's place, after the type. Without its words it is its
 * icon, or a dot for the trouble, and its words are the tooltip. `ticking`, it
 * ends in what is left of an unlock. As a `copy` it is only the look of it, to
 * be measured.
 */
export function ModeChip({
  words = "all",
  ticking = false,
  copy = false,
  className,
}: {
  words?: Words;
  ticking?: boolean;
  copy?: boolean;
  className?: string;
}) {
  const chip = useChip();
  if (!chip) return null;
  const folded = words === "none" || (words === "notable" && !isNotable(chip));
  const { unlockedUntil } = chip.access;
  const left = !ticking || unlockedUntil === null ? undefined : unlockedUntil;
  const face = (
    <ChipFace
      chip={chip}
      folded={folded}
      left={
        left === undefined ? undefined : copy ? (
          <span className="tabular-nums">{WIDEST_COUNTDOWN}</span>
        ) : (
          <Countdown key={left} until={left} />
        )
      }
    />
  );
  const classes = cn(CHIP, folded && "w-6 justify-center px-0", className);
  if (copy) return <span className={classes}>{face}</span>;
  // Its own state per context, so a popover left open on one never opens on
  // the next.
  return (
    <Chip key={chip.context} chip={chip} folded={folded} className={classes}>
      {face}
    </Chip>
  );
}

/** What an unlock's fifteen minutes take at most. */
const WIDEST_COUNTDOWN = "15:00";

function ChipFace({
  chip: { access, label, trouble },
  folded,
  left,
}: {
  chip: ChipWords;
  folded: boolean;
  left: ReactNode;
}) {
  if (folded && trouble) {
    return <StatusDot tone={trouble.tone} pulse={trouble.tone === "warn"} />;
  }
  const Icon = access.unlockedUntil
    ? LockOpen
    : access.source.kind === "unmarked"
      ? Tag
      : access.mode === "read-only"
        ? Lock
        : access.mode === "guarded"
          ? ShieldAlert
          : undefined;
  const Shown = Icon ?? (folded ? Tag : undefined);
  return (
    <>
      {Shown && <Shown aria-hidden className="size-3 shrink-0" />}
      {!folded && (
        <span className="truncate">
          {label}
          {trouble && (
            <>
              {" "}
              <span className="twigo-mode-trouble" data-trouble={trouble.tone}>
                · {trouble.words}
              </span>
            </>
          )}
          {left && <> {left}</>}
        </span>
      )}
    </>
  );
}

function Chip({
  chip,
  folded,
  className,
  children,
}: {
  chip: ChipWords;
  folded: boolean;
  className: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const { access, context, color, trouble } = chip;
  const said = saidOf(chip);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <TooltipTrigger asChild>
          <PopoverTrigger asChild>
            <button
              type="button"
              {...(access.source.kind === "unmarked"
                ? { className: cn(className, LIVE, "text-support") }
                : {
                    className: cn(className, LIVE),
                    style: { color: contextInk(color) },
                  })}
            >
              <span className="sr-only">
                Mode of {context}: {folded && said}
              </span>{" "}
              {children}
            </button>
          </PopoverTrigger>
        </TooltipTrigger>
        {(folded || trouble) && (
          <TooltipContent side="bottom" className="wrap-anywhere">
            {folded && <p>{said}</p>}
            {trouble && <p>{trouble.why}</p>}
          </TooltipContent>
        )}
      </Tooltip>
      <PopoverContent
        aria-label={`Mode of ${context}`}
        className="w-[26rem] p-3 text-xs"
        // Radix focuses the first control, Read-write, where a second Enter
        // would open up a production context.
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          (event.currentTarget as HTMLElement | null)?.focus({
            preventScroll: true,
          });
        }}
      >
        <ModeDetails context={context} access={access} trouble={trouble} />
      </PopoverContent>
    </Popover>
  );
}

function ModeDetails({
  context,
  access,
  trouble,
}: {
  context: string;
  access: ContextAccess;
  trouble: Trouble | undefined;
}) {
  const { commands, keys } = useWorkbench();
  const locked = unchangeable(access.source);
  const unread = access.source.kind === "protectionUnreadable";
  const run = (command: string, args: unknown) => {
    void commands.execute(command, keys.lookup(null), args);
  };
  return (
    <div className="grid gap-3">
      <div className="grid gap-1">
        <div className="font-medium">{context}</div>
        {trouble && (
          <TonedText tone={trouble.tone} className="wrap-anywhere">
            {trouble.why}
          </TonedText>
        )}
        <div className="text-support">{modeHelp(access.mode)}</div>
      </div>
      <Row label="Mode">
        {locked ? (
          <span className="font-medium">{modeLabel(access.mode)}</span>
        ) : (
          <Segmented<Mode>
            label="Mode"
            items={MODES.map((mode) => ({
              value: mode,
              label: modeLabel(mode),
            }))}
            value={currentMode(access)}
            onChange={(value) => {
              // The pressed one changes nothing: pressing the guarded of an
              // unlock would end its relock for good.
              if (value === currentMode(access)) return;
              const args: SetArgs<Mode> = { context, value };
              run(SET_CONTEXT_MODE, args);
            }}
          />
        )}
      </Row>
      <Row label="Type">
        {unread ? (
          <span className="font-medium">
            {access.environment === null
              ? "None"
              : environmentLabel(access.environment)}
          </span>
        ) : (
          <Segmented<TypeChoice>
            label="Type"
            items={[
              { value: NO_TYPE, label: "None" },
              ...ENVIRONMENTS.map((environment) => ({
                value: environment,
                label: environmentLabel(environment),
              })),
            ]}
            value={access.environment ?? NO_TYPE}
            onChange={(value) => {
              if (value === (access.environment ?? NO_TYPE)) return;
              const args: SetArgs<Environment> = {
                context,
                value: value === NO_TYPE ? null : value,
              };
              run(SET_CONTEXT_ENVIRONMENT, args);
            }}
          />
        )}
      </Row>
      <div className="text-support">
        {describeAccess(access)}
        {access.source.kind === "user" && (
          <>
            {" "}
            <LinkButton
              onClick={() => {
                const args: SetArgs<Mode> = { context, value: null };
                run(SET_CONTEXT_MODE, args);
              }}
            >
              Use the default
            </LinkButton>
          </>
        )}
      </div>
      {unread && (
        <Button
          size="sm"
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            run(START_OVER_PROTECTION, undefined);
          }}
        >
          <RotateCcw aria-hidden className="size-3.5" />
          Start Over…
        </Button>
      )}
      {access.mode === "read-only" && !locked && (
        <Button
          size="sm"
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            run(UNLOCK_CONTEXT, undefined);
          }}
        >
          <LockOpen aria-hidden className="size-3.5" />
          Unlock for 15 minutes
        </Button>
      )}
      {access.unlockedUntil !== null && (
        <Button
          size="sm"
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            run(RELOCK_CONTEXT, undefined);
          }}
        >
          <Lock aria-hidden className="size-3.5" />
          Lock now
        </Button>
      )}
    </div>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[3rem_minmax(0,1fr)] items-center gap-2">
      <span className="text-support">{label}</span>
      <div className="min-w-0">{children}</div>
    </div>
  );
}
