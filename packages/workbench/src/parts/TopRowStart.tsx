import { useState } from "react";
import { ChevronDown } from "lucide-react";
import type { IDockviewHeaderActionsProps } from "dockview-react";
import type { Space } from "@twigo/protocol";
import {
  cn,
  CutInTheMiddle,
  STAGE_COPIES,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  useStage,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { CLUSTER_SWATCH, ContextSwatch } from "./ContextSwatch";
import { rowOf, useTopPlace } from "./dockTop";
import { GoToButton } from "./GoTo";
import { ModeChip, type Words } from "./ModeChip";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { ScopePicker } from "./ScopePicker";
import { SideBarToggle } from "./SideBarToggle";
import { ownName } from "./spaceBadge";
import { SpaceTile } from "./SpaceTile";
import { NAME_SEPARATOR, OWN_NAME_FLOOR, STRIP_LEAVES } from "./strip";
import { useChipShown } from "./useChip";
import { useHandOnFocus } from "./useHandOnFocus";
import { useRowStart } from "./useRowStart";

interface Stage {
  readonly goTo: boolean;
  readonly name: "words" | "tile";
  readonly mode: Words;
  readonly scope: "words" | "icon" | "none";
}

/**
 * What gives way as the row narrows, one more at each stage: the namespaces'
 * words, those of a mode to notice, Go to and the namespaces, which keys still
 * open, and last the cluster's name for its tile, since it says where an action
 * lands. The tabs and the tools between the row's ends give way before the
 * first of them, down to `STRIP_LEAVES`.
 */
const STAGES: readonly [Stage, ...Stage[]] = [
  { goTo: true, name: "words", mode: "notable", scope: "words" },
  { goTo: true, name: "words", mode: "notable", scope: "icon" },
  { goTo: true, name: "words", mode: "none", scope: "icon" },
  { goTo: false, name: "words", mode: "none", scope: "none" },
  { goTo: false, name: "tile", mode: "none", scope: "none" },
];

/** Where the window's top row starts, in the group that stands there. */
export function GroupStart({ group }: IDockviewHeaderActionsProps) {
  const { starts } = useTopPlace(group);
  return starts && <TopRowStart />;
}

/**
 * What the window's top row starts with while the side bar is hidden
 * (ARCHITECTURE 4.1): room for the window's buttons, the button that shows the
 * side bar, and what its top and its card say, Go to, the cluster, its mode and
 * its namespaces.
 */
export function TopRowStart() {
  const { sideBar } = useWorkbench();
  useChanges(sideBar.changes);
  const start = useRowStart();
  if (sideBar.shown) return null;
  return (
    <PanelBoundary
      label="Cluster"
      fallback={(crash) => (
        <div
          style={{ paddingLeft: start }}
          className="flex h-full items-center"
        >
          <PartCrash crash={crash} iconOnly />
        </div>
      )}
    >
      <Start start={start} />
    </PanelBoundary>
  );
}

function Start({ start }: { start: number }) {
  const { spaces, keybindings } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(keybindings.changes);
  const chip = useChipShown();
  const hand = useHandOnFocus<HTMLDivElement>();
  const [shown, setShown] = useState<HTMLElement | null>(null);
  const [copies, setCopies] = useState<HTMLElement | null>(null);
  const space = spaces.active;
  const namespaces = space ? spaces.state(space.id).namespaces : [];
  const { stage } = useStage(
    STAGES,
    rowOf(shown),
    copies,
    JSON.stringify([space?.name, chip, namespaces, start]),
  );
  return (
    <div ref={hand} className="relative flex h-full shrink-0">
      <div
        ref={setShown}
        style={{ paddingLeft: start }}
        className="flex items-center"
      >
        <Parts space={space} stage={stage} />
      </div>
      <div aria-hidden ref={setCopies} className={STAGE_COPIES}>
        {STAGES.map((each, index) => (
          <div
            key={index}
            style={{ paddingLeft: start, paddingRight: STRIP_LEAVES }}
            className="flex w-max items-center"
          >
            <Parts space={space} stage={each} copy />
          </div>
        ))}
      </div>
    </div>
  );
}

const ICON = "size-6 shrink-0";

function Parts({
  space,
  stage: { goTo, name, mode, scope },
  copy = false,
}: {
  space: Space | undefined;
  stage: Stage;
  copy?: boolean;
}) {
  return (
    <>
      {copy ? <span className={ICON} /> : <SideBarToggle />}
      {goTo && (copy ? <span className={ICON} /> : <GoToButton />)}
      {space && (
        <>
          <ClusterPicker space={space} tile={name === "tile"} copy={copy} />
          <ModeChip words={mode} ticking copy={copy} />
          {scope !== "none" && (
            <ScopePicker
              folded={scope === "icon"}
              copy={copy}
              className="ml-0.5 max-w-40 text-body"
            />
          )}
          <span aria-hidden className="mx-1.5 h-4 w-px shrink-0 bg-border" />
        </>
      )}
    </>
  );
}

/** The active cluster, which it opens the picker of. */
function ClusterPicker({
  space,
  tile,
  copy,
}: {
  space: Space;
  tile: boolean;
  copy: boolean;
}) {
  const { colors, quickAccess } = useWorkbench();
  useChanges(colors.changes);
  const face = tile ? (
    <SpaceTile space={space} size="sm" />
  ) : (
    <>
      <ContextSwatch color={colors.ofSpace(space)} className={CLUSTER_SWATCH} />
      <CutInTheMiddle
        text={ownName(space.name)}
        floor={OWN_NAME_FLOOR}
        separator={NAME_SEPARATOR}
      />
      <ChevronDown aria-hidden className="size-3.5 shrink-0 text-support" />
    </>
  );
  const classes = cn(
    "ml-1 flex h-6 max-w-50 shrink-0 items-center gap-1.5 rounded-md text-body font-semibold",
    tile ? "px-0.5" : "px-1.5",
  );
  if (copy) return <span className={classes}>{face}</span>;
  const whole = space.contexts.join(" + ");
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={`Switch cluster, ${whole}`}
          onClick={() => {
            quickAccess.show("ctx ");
          }}
          className={cn(
            classes,
            "outline-none hover:bg-row-hover focus-visible:shadow-[var(--focus-ring)]",
          )}
        >
          {face}
        </button>
      </TooltipTrigger>
      <TooltipContent className="wrap-anywhere">{whole}</TooltipContent>
    </Tooltip>
  );
}
