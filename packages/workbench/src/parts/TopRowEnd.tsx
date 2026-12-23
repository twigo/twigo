import { useState } from "react";
import type { IDockviewHeaderActionsProps } from "dockview-react";
import { STAGE_COPIES, useClientWidth, useStage } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { rowOf, startOf, useTopPlace } from "./dockTop";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { SessionsButton } from "./SessionsButton";
import { STRIP_LEAVES } from "./strip";
import { useHiddenSessions } from "./useHiddenSessions";
import { WaitsButton } from "./WaitsButton";

/** Whether what waits has its words. */
const STAGES: readonly [boolean, boolean] = [true, false];

/** Where the window's top row ends, in the group that stands there. */
export function GroupEnd({
  group,
}: Pick<IDockviewHeaderActionsProps, "group">) {
  const { starts, ends } = useTopPlace(group);
  return ends && <TopRowEnd shared={starts} />;
}

/**
 * What the window's top row ends with while the side bar is hidden
 * (ARCHITECTURE 4.1): what its foot says, the sessions of a hidden panel as
 * their number and what waits, in words where the row's start, `shared` with it
 * or not, and what stands between them leave the room.
 */
export function TopRowEnd({ shared = false }: { shared?: boolean }) {
  const { sideBar } = useWorkbench();
  useChanges(sideBar.changes);
  if (sideBar.shown) return null;
  return (
    <PanelBoundary
      label="What waits"
      fallback={(crash) => <PartCrash crash={crash} iconOnly />}
    >
      <End shared={shared} />
    </PanelBoundary>
  );
}

function End({ shared }: { shared: boolean }) {
  const { waits } = useWorkbench();
  useChanges(waits.changes);
  const sessions = useHiddenSessions();
  const [shown, setShown] = useState<HTMLElement | null>(null);
  const [copies, setCopies] = useState<HTMLElement | null>(null);
  const row = rowOf(shown);
  const start = useClientWidth(shared ? startOf(row) : null);
  const [first, ...more] = waits.list;
  const { stage: words } = useStage(
    STAGES,
    row,
    copies,
    JSON.stringify([start, sessions, first?.text, more.length]),
  );
  if (sessions === 0 && !first) return null;
  return (
    <div ref={setShown} className="relative flex items-center gap-1">
      <SessionsButton />
      <WaitsButton look={words ? "words" : "icon"} />
      <div aria-hidden ref={setCopies} className={STAGE_COPIES}>
        {STAGES.map((each) => (
          <div
            key={String(each)}
            style={{ paddingLeft: start + STRIP_LEAVES }}
            className="flex w-max items-center gap-1"
          >
            <SessionsButton copy />
            <WaitsButton look={each ? "words" : "icon"} copy />
          </div>
        ))}
      </div>
    </div>
  );
}
