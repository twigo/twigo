import type { CSSProperties } from "react";
import { PanelLeft } from "lucide-react";
import { IconButton } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { Clusters } from "./Clusters";
import { useModeCues } from "./modeCues";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { TOGGLE_SIDE_BAR } from "./sideBar";
import { SidePlaces } from "./SidePlaces";
import { useHandOnFocus } from "./useHandOnFocus";

/**
 * The side bar (ARCHITECTURE 4.1), as tall as the window at its left: the open
 * clusters, then the places of the active one. Its top takes the active
 * cluster's colour, and a production one's in the light that goes on over the
 * title bar (6.4). Its top row drags the window and leaves the window's
 * buttons their room. Hidden, it is not mounted, so that no source of places
 * works for it.
 */
export function SideBarArea() {
  const { spaces, colors, commands, keys } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(colors.changes);
  const space = spaces.active;
  const color = space && colors.ofSpace(space);
  const { strong } = useModeCues();
  const ref = useHandOnFocus<HTMLElement>();
  return (
    <section
      ref={ref}
      aria-label="Side Bar"
      data-color={color}
      data-strong={strong ? "" : undefined}
      style={
        color &&
        ({
          "--twigo-context": `var(--context-${color})`,
          "--twigo-context-ink": `var(--context-${color}-ink)`,
        } as CSSProperties)
      }
      className="twigo-side flex h-full min-h-0 flex-col bg-sidebar"
    >
      <div
        data-tauri-drag-region="deep"
        className="flex h-9 shrink-0 items-center justify-end pr-1.5"
      >
        <IconButton
          icon={PanelLeft}
          label="Hide the side bar"
          onClick={() => {
            void commands.execute(TOGGLE_SIDE_BAR, keys.lookup(null));
          }}
        />
      </div>
      <PanelBoundary
        label="Clusters"
        fallback={(crash) => <PartCrash crash={crash} className="h-7 px-3.5" />}
      >
        <Clusters />
      </PanelBoundary>
      <div className="min-h-0 flex-1">
        {space && (
          <PanelBoundary key={space.id} label="Places">
            <SidePlaces space={space.id} />
          </PanelBoundary>
        )}
      </div>
    </section>
  );
}
