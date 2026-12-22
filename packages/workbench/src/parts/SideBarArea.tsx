import { useChanges, useWorkbench } from "../react";
import { Clusters } from "./Clusters";
import { GoToField } from "./GoTo";
import { PanelBoundary, PartCrash, type Crash } from "./PanelBoundary";
import { SideBarToggle } from "./SideBarToggle";
import { SideFoot } from "./SideFoot";
import { SidePlaces } from "./SidePlaces";
import { useHandOnFocus } from "./useHandOnFocus";
import { useRowStart } from "./useRowStart";

const crashed = (crash: Crash) => (
  <PartCrash crash={crash} className="h-7 px-3.5" />
);

/**
 * The side bar (ARCHITECTURE 4.1), as tall as the window at its left: the
 * window's buttons with the button that hides it and Go to, in the window's top
 * row, then the open clusters, the places of the active one, and what waits.
 * Its top row drags the window. Hidden, it is not mounted, so that no source of
 * places works for it.
 */
export function SideBarArea() {
  const { spaces } = useWorkbench();
  useChanges(spaces.changes);
  const start = useRowStart();
  const space = spaces.active;
  const ref = useHandOnFocus<HTMLElement>();
  return (
    <section
      ref={ref}
      aria-label="Side Bar"
      className="flex h-full min-h-0 flex-col bg-sidebar"
    >
      <div
        data-tauri-drag-region="deep"
        style={{ paddingLeft: start }}
        className="flex h-10 shrink-0 items-center gap-1 pr-1.5"
      >
        <SideBarToggle />
        <PanelBoundary
          label="Go to"
          fallback={(crash) => <PartCrash crash={crash} />}
        >
          <GoToField className="flex-1" />
        </PanelBoundary>
      </div>
      <PanelBoundary label="Clusters" fallback={crashed}>
        <Clusters />
      </PanelBoundary>
      <div className="min-h-0 flex-1">
        {space && (
          <PanelBoundary key={space.id} label="Places">
            <SidePlaces space={space.id} />
          </PanelBoundary>
        )}
      </div>
      <PanelBoundary label="What waits" fallback={crashed}>
        <SideFoot />
      </PanelBoundary>
    </section>
  );
}
