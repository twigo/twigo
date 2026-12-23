import { useState } from "react";
import { ChevronRight, Lock, LockOpen, Plus } from "lucide-react";
import * as v from "valibot";
import type { ContextColor, Space } from "@twigo/protocol";
import {
  ActionContextMenu,
  Button,
  cn,
  Count,
  CutInTheMiddle,
  IconButton,
  ShareBar,
  StatusDot,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { RELOCK_CONTEXT } from "../spaces/modeCommands";
import { accessOfSpace, chipLabel, lockOf } from "../spaces/modes";
import type { SpaceConnection, SpaceHealth } from "../spaces/status";
import { appKey } from "../state/keys";
import { CLUSTER_SWATCH, ContextSwatch } from "./ContextSwatch";
import { Countdown } from "./Countdown";
import { ModeChip } from "./ModeChip";
import { ScopePicker } from "./ScopePicker";
import { ownName } from "./spaceBadge";
import { NAME_FLOOR, NAME_SEPARATOR, OWN_NAME_FLOOR } from "./strip";
import { useHandOnFocus } from "./useHandOnFocus";

/** Past this many clusters the rest wait behind `N more`, so that the places stay in sight. */
const SHOWN = 6;

/** The active cluster's card, in its colour. */
const CARD: Readonly<Record<ContextColor, string>> = {
  red: "before:bg-context-red/13",
  orange: "before:bg-context-orange/13",
  yellow: "before:bg-context-yellow/13",
  green: "before:bg-context-green/13",
  blue: "before:bg-context-blue/13",
  purple: "before:bg-context-purple/13",
};

/** Whether the group is open, and whether it shows the clusters past the sixth: the app's, as the clusters are. */
const FOLD = appKey("parts/clusters", {
  version: 1,
  schema: v.object({ open: v.boolean(), all: v.boolean() }),
  fallback: { open: true, all: false },
});

/** A row under the clusters that says something and does something. */
const NOTE_ROW =
  "relative isolate flex h-[26px] w-full items-center pr-3.5 pl-9 text-left text-xs text-support outline-none before:absolute before:inset-x-1.5 before:inset-y-0 before:-z-10 before:rounded-md hover:before:bg-row-hover focus-visible:shadow-[inset_var(--focus-ring)]";

const countedOf = (state: SpaceConnection | undefined) =>
  state?.failing && "count" in state.failing ? state.failing : undefined;

/**
 * The open clusters by name (ARCHITECTURE 4.2), the active one as a card with
 * its mode, its namespaces and the health of its pods, and ⌘1..9 by position. Past six the
 * rest wait behind `N more`, and the caption folds the group to the active one.
 */
export function Clusters() {
  const workbench = useWorkbench();
  const { spaces, catalog, menus, keybindings, spaceStatus, colors, state } =
    workbench;
  useChanges(spaces.changes);
  useChanges(catalog.changes);
  useChanges(menus.changes);
  useChanges(keybindings.changes);
  useChanges(spaceStatus.changes);
  useChanges(colors.changes);
  const [fold, setFold] = useState(() => state.get(null, FOLD));
  const keep = (next: typeof fold) => {
    setFold(next);
    state.set(null, FOLD, next);
  };
  const { open, all } = fold;
  const active = spaces.active?.id;
  const list = spaces.list;
  // The active one always shows, and a seventh alone takes no `N more`.
  const shows = (space: Space, index: number) =>
    space.id === active ||
    (open && (all || index < SHOWN || list.length === SHOWN + 1));
  const hidden = list.filter((space, index) => !shows(space, index));
  const failing = hidden.reduce(
    (sum, space) => sum + (countedOf(spaceStatus.get(space.id))?.count ?? 0),
    0,
  );
  const openCluster = () => {
    workbench.quickAccess.show("ctx ");
  };
  return (
    <nav
      aria-label="Clusters"
      className="flex max-h-1/2 shrink-0 flex-col pb-1"
    >
      <div className="flex h-7 shrink-0 items-center justify-between pr-1.5 pl-3.5">
        <h2 className="text-2xs font-semibold text-support">
          <button
            type="button"
            aria-expanded={open}
            onClick={() => {
              keep({ ...fold, open: !open });
            }}
            className="group/caption flex items-center rounded-xs outline-none hover:text-content focus-visible:shadow-[var(--focus-ring)]"
          >
            Clusters
            <ChevronRight
              aria-hidden
              className={cn(
                "ml-0.5 size-3 text-quiet",
                open && "rotate-90 opacity-0 group-hover/caption:opacity-100",
              )}
            />
          </button>
        </h2>
        <span className="flex items-center gap-1">
          {!open && <Failing count={failing} />}
          <IconButton
            icon={Plus}
            label="Open a cluster"
            onClick={openCluster}
          />
        </span>
      </div>
      <div className="min-h-0 overflow-y-auto [scrollbar-width:thin]">
        {list.map(
          (space, index) =>
            shows(space, index) && (
              <ClusterRow
                key={space.id}
                space={space}
                index={index}
                active={space.id === active}
              />
            ),
        )}
        {list.length === 0 && (
          <button type="button" onClick={openCluster} className={NOTE_ROW}>
            No cluster open <span className="ml-auto text-content">Open…</span>
          </button>
        )}
        {open && list.length > SHOWN + 1 && (all || hidden.length > 0) && (
          <button
            type="button"
            onClick={() => {
              keep({ ...fold, all: !all });
            }}
            className={NOTE_ROW}
          >
            {all ? "Show fewer" : `${String(hidden.length)} more`}{" "}
            <span className="ml-auto">
              <Failing count={failing} />
            </span>
          </button>
        )}
      </div>
    </nav>
  );
}

/** How many pods fail, as a dot and a count, named by what it stands for. */
function Failing({ count, words }: { count: number; words?: string }) {
  if (count === 0) return null;
  return (
    <span
      role="img"
      aria-label={words ?? `${count.toLocaleString("en")} failing`}
      className="inline-flex items-center gap-1 text-xs"
    >
      <StatusDot tone="error" />
      <Count value={count} tone="error" />
    </span>
  );
}

/** What is left of the active context's unlock, which Rust ends by itself, and a way to end it now (ARCHITECTURE 6.4). */
function Unlocked({ until }: { until: number }) {
  const { commands, keys } = useWorkbench();
  const ref = useHandOnFocus<HTMLParagraphElement>();
  return (
    <p
      ref={ref}
      className="flex items-center justify-between gap-2 text-xs text-warn-foreground"
    >
      <span className="min-w-0 truncate">
        Locks again in <Countdown key={until} until={until} />
      </span>{" "}
      <Button
        size="sm"
        variant="outline"
        onClick={() => {
          void commands.execute(RELOCK_CONTEXT, keys.lookup(null));
        }}
      >
        Lock now
      </Button>
    </p>
  );
}

const healthRuns = ({ failing, pending, healthy }: SpaceHealth) =>
  [
    { tone: "error", count: failing },
    { tone: "warn", count: pending },
    { tone: "ok", count: healthy },
  ] as const;

function ClusterRow({
  space,
  index,
  active,
}: {
  space: Space;
  index: number;
  active: boolean;
}) {
  const workbench = useWorkbench();
  const { spaces, colors, catalog, keybindings, spaceStatus, keys } = workbench;
  const color = colors.ofSpace(space);
  const access = accessOfSpace(catalog, space);
  const unlockedUntil = access?.unlockedUntil ?? null;
  const lock = lockOf(access);
  const state = spaceStatus.get(space.id);
  const counted = countedOf(state);
  const health = state?.health;
  const ref = useHandOnFocus<HTMLDivElement>();
  const binding = keybindings.primary(
    `workbench.action.selectSpace${String(index + 1)}`,
  );
  const shortcut = binding && keybindings.label(binding.presses);
  const words =
    access && (lock || access.source.kind === "unmarked")
      ? chipLabel(access)
      : undefined;
  const Mark = lock === "open" ? LockOpen : Lock;
  return (
    <ActionContextMenu
      actions={workbench.actions("space/context", keys.lookup(null), space.id)}
    >
      <div
        ref={ref}
        className={cn(
          "relative isolate before:absolute before:inset-x-1.5 before:inset-y-0 before:-z-10 before:rounded-md",
          active
            ? color
              ? CARD[color]
              : "before:bg-row-active"
            : "hover:before:bg-row-hover",
        )}
      >
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-current={active}
              onClick={() => {
                spaces.select(space.id);
              }}
              className="flex h-[26px] w-full items-center gap-2 pr-3.5 pl-3 text-left text-body outline-none focus-visible:shadow-[inset_var(--focus-ring)]"
            >
              <span
                aria-hidden
                className="flex size-4 shrink-0 items-center justify-center"
              >
                <ContextSwatch color={color} className={CLUSTER_SWATCH} />
              </span>
              <span
                className={cn(
                  "min-w-0 truncate",
                  active && "font-semibold text-strong",
                )}
              >
                <CutInTheMiddle
                  text={ownName(space.name)}
                  floor={OWN_NAME_FLOOR}
                  separator={NAME_SEPARATOR}
                  aria-hidden
                />
                <span className="sr-only select-none">{space.name}</span>
              </span>{" "}
              {lock && !active && (
                <Mark
                  aria-hidden
                  data-lock={lock}
                  className="size-3 shrink-0 text-quiet"
                />
              )}
              <span className="ml-auto flex shrink-0 items-center">
                {counted ? (
                  <Failing count={counted.count} words={counted.words} />
                ) : (
                  state &&
                  (state.tone === "error" || state.tone === "warn") && (
                    <StatusDot
                      tone={state.tone}
                      pulse={state.tone === "warn"}
                      label={state.label}
                    />
                  )
                )}
              </span>
            </button>
          </TooltipTrigger>
          <TooltipContent
            side="right"
            className="max-w-(--radix-tooltip-content-available-width)"
          >
            <div className="flex items-center gap-2 whitespace-nowrap">
              <span className="min-w-0">
                <CutInTheMiddle
                  text={space.contexts.join(" + ")}
                  floor={NAME_FLOOR}
                  separator={NAME_SEPARATOR}
                />
              </span>
              {words && <span className="text-support">{words}</span>}
              {shortcut && <span className="text-support">{shortcut}</span>}
              {state && state.trouble === undefined && (
                <span className="text-support">{state.label}</span>
              )}
              {state?.version && (
                <span className="text-support">Kubernetes {state.version}</span>
              )}
              {counted && <span className="text-support">{counted.words}</span>}
            </div>
            {state?.trouble !== undefined && (
              <p className="max-w-sm wrap-anywhere text-support">
                {state.label}
              </p>
            )}
            {state?.failing?.uncounted && (
              <p className="max-w-sm text-support">{state.failing.uncounted}</p>
            )}
          </TooltipContent>
        </Tooltip>
        {active && (
          <div className="pr-3.5 pb-2 pl-9">
            <ModeChip className="-ml-1 w-fit" />
            {unlockedUntil !== null && <Unlocked until={unlockedUntil} />}
            <ScopePicker className="relative isolate -ml-1 w-fit max-w-full px-1 text-xs before:absolute before:inset-x-0 before:inset-y-0.5 before:-z-10 before:rounded-sm hover:bg-transparent hover:before:bg-row-hover" />
            <ShareBar
              label={health?.words ?? "Pods not counted"}
              runs={health ? healthRuns(health) : []}
              className={cn(
                "mt-1.5",
                state?.trouble !== undefined && "opacity-40",
              )}
            />
          </div>
        )}
      </div>
    </ActionContextMenu>
  );
}
