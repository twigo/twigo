import { Lock, LockOpen, Plus } from "lucide-react";
import type { ContextAccess, Space } from "@twigo/protocol";
import {
  ActionContextMenu,
  cn,
  Count,
  CutInTheMiddle,
  StatusDot,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { accessOfSpace, chipLabel, lockOf } from "../spaces/modes";
import type { SpaceConnection } from "../spaces/status";
import { useChanges, useWorkbench } from "../react";
import { SpaceTile } from "./SpaceTile";

const CONTEXTS_FLOOR = 28;
const CONTEXTS_SEPARATOR = /[:/]/;

/**
 * The open spaces as tiles, Lens's hotbar (ARCHITECTURE 4.2): one per
 * cluster, each with its connection as a dot, ⌘1..9 by position, and a
 * button that opens any context.
 */
export function SpaceRail() {
  const workbench = useWorkbench();
  const {
    spaces,
    keybindings,
    quickAccess,
    spaceStatus,
    keys,
    menus,
    catalog,
  } = workbench;
  useChanges(spaces.changes);
  useChanges(catalog.changes);
  useChanges(menus.changes);
  useChanges(keybindings.changes);
  useChanges(spaceStatus.changes);
  const active = spaces.active?.id;
  return (
    <nav
      aria-label="Spaces"
      className="flex w-12 shrink-0 flex-col items-center gap-1.5 border-r border-border bg-shell py-1.5"
    >
      {spaces.list.map((space, index) => {
        const binding = keybindings.primary(
          `workbench.action.selectSpace${String(index + 1)}`,
        );
        return (
          <ActionContextMenu
            key={space.id}
            actions={workbench.actions(
              "space/context",
              keys.lookup(null),
              space.id,
            )}
          >
            <div className="w-full">
              <RailTile
                space={space}
                state={spaceStatus.get(space.id)}
                access={accessOfSpace(catalog, space)}
                selected={space.id === active}
                shortcut={binding && keybindings.label(binding.presses)}
                onSelect={() => {
                  spaces.select(space.id);
                }}
              />
            </div>
          </ActionContextMenu>
        );
      })}
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            type="button"
            aria-label="Open a space"
            onClick={() => {
              quickAccess.show("ctx ");
            }}
            className="flex size-8 items-center justify-center rounded-md text-support hover:bg-row-hover hover:text-content"
          >
            <Plus className="size-4" />
          </button>
        </TooltipTrigger>
        <TooltipContent side="right">Open a space</TooltipContent>
      </Tooltip>
    </nav>
  );
}

/** What fails in the space, counted on the tile's top right corner, which the lock and the dot below leave free. */
function FailingMark({ count, words }: { count: number; words: string }) {
  return (
    <span
      role="img"
      aria-label={words}
      className="absolute -top-[5px] -right-[5px] flex h-[13px] min-w-[13px] items-center justify-center rounded-sm bg-shell px-0.5 text-2xs leading-[13px] font-medium"
    >
      <Count value={count} tone="error" />
    </span>
  );
}

/** A lock on the tile's bottom left corner, which the connection dot at the right one leaves free. */
function LockMark({ lock }: { lock: "shut" | "open" }) {
  const Icon = lock === "open" ? LockOpen : Lock;
  return (
    <span
      aria-hidden
      data-lock={lock}
      className="absolute -bottom-[5px] -left-[5px] flex size-[13px] items-center justify-center rounded-sm bg-shell text-content"
    >
      <Icon className="size-2.5" />
    </span>
  );
}

function RailTile({
  space,
  state,
  access,
  selected,
  shortcut,
  onSelect,
}: {
  space: Space;
  state: SpaceConnection | undefined;
  access: ContextAccess | undefined;
  selected: boolean;
  shortcut: string | undefined;
  onSelect: () => void;
}) {
  const lock = lockOf(access);
  const words =
    access && (lock || access.source.kind === "unmarked")
      ? chipLabel(access)
      : undefined;
  const failing = state?.failing;
  const counted =
    failing && "count" in failing && failing.count > 0 ? failing : undefined;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-current={selected}
          onClick={onSelect}
          className="group relative flex w-full justify-center"
        >
          <span
            aria-hidden
            className={cn(
              "absolute top-1/2 left-0 w-0.5 -translate-y-1/2 rounded-r-full bg-content",
              selected ? "h-5" : "h-0",
            )}
          />
          <SpaceTile
            space={space}
            label={space.name}
            className={
              selected
                ? "ring-1 ring-content/60"
                : "group-hover:ring-1 group-hover:ring-border"
            }
          >
            {lock && <LockMark lock={lock} />}
            {state && (
              <StatusDot
                tone={state.tone}
                pulse={state.tone === "warn"}
                size="md"
                className="absolute -right-[3px] -bottom-[3px] size-[9px] ring-2 ring-shell"
              />
            )}
            {counted && (
              <>
                {" "}
                <FailingMark {...counted} />
              </>
            )}
          </SpaceTile>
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
              floor={CONTEXTS_FLOOR}
              separator={CONTEXTS_SEPARATOR}
            />
          </span>
          {words && <span className="text-support">{words}</span>}
          {shortcut && <span className="text-support">{shortcut}</span>}
          {state && <span className="text-support">{state.label}</span>}
          {counted && <span className="text-support">{counted.words}</span>}
        </div>
        {failing?.uncounted && (
          <p className="max-w-sm text-support">{failing.uncounted}</p>
        )}
      </TooltipContent>
    </Tooltip>
  );
}
