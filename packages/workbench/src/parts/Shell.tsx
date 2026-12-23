import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Allotment, LayoutPriority, type AllotmentHandle } from "allotment";
import { cn, Toaster } from "@twigo/ui";
import { QuickAccessWidget } from "../quickaccess/QuickAccessWidget";
import { useChanges, useWorkbench } from "../react";
import { SignInPanel } from "./credentials/SignInPanel";
import { ReviewDialog, TrustDialog } from "./credentials/TrustDialog";
import { AgentsHost } from "../agents/AgentsHost";
import { ApprovalHost } from "../approvals/ApprovalHost";
import { ReportDialog } from "../report/ReportDialog";
import { ConfirmHost } from "../operations/ConfirmHost";
import { Announcer } from "./Announcer";
import type { Docks } from "./dockTop";
import { EditorArea } from "./EditorArea";
import { ChordHint } from "./ChordHint";
import {
  PanelBoundary,
  PanelCrash,
  PartCrash,
  type Crash,
} from "./PanelBoundary";
import { PanelArea } from "./PanelArea";
import { SideBarArea } from "./SideBarArea";
import { TopRow } from "./TopRow";

/** The window's top row, as tall as the strips at its top (`[data-top]` in `styles.css`), the side bar's top and `TopRow` beside them. */
const TOP_ROW = 36;

/** What the window's top row lets hang under its right end. */
const FLOATING =
  "absolute top-10 right-2 z-50 rounded-lg border border-border bg-popover/90 text-popover-foreground shadow-lg backdrop-blur-xl";

/** A crashed part at the window's top, under a row that still drags the window. */
const crashedAtTop = (crash: Crash) => (
  <div className="flex h-full flex-col">
    <TopRow />
    <div className="min-h-0 flex-1">
      <PanelCrash crash={crash} />
    </div>
  </div>
);

type Sized = "sidebar" | "panel";

const DEFAULT_SIZE: Readonly<Record<Sized, number>> = {
  sidebar: 256,
  panel: 340,
};

/**
 * The parts of ARCHITECTURE 4.1: the side bar beside the editor area over the
 * panel, from the window's top edge to its lower one, so that the tabs are the
 * window's top row.
 * Whether the side bar shows is the app's; whether the panel does belongs to
 * the active space, so the split of the editor area and the panel remounts
 * with it. Sizes are the app's.
 */
export function Shell() {
  const workbench = useWorkbench();
  const { spaces, sizes, keybindings, sideBar } = workbench;
  useChanges(spaces.changes);
  useChanges(sizes.changes);
  useChanges(sideBar.changes);
  const [panelHeight, setPanelHeight] = useState(0);
  const split = useRef<AllotmentHandle>(null);
  const dragging = useRef(false);
  const [docks] = useState<Docks>(() => new Set());

  // The docks take the width the side bar leaves them as it comes and goes, so
  // that what the window's top row starts with reads its room before a frame
  // is painted.
  useLayoutEffect(() => {
    for (const layOut of docks) layOut();
  }, [docks, sideBar.shown]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      keybindings.dispatch(event);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [keybindings]);

  const space = spaces.active;
  const state = space ? spaces.state(space.id).panel : undefined;
  const panel = state?.visible ?? false;
  const maximized = panel && (state?.maximized ?? false);
  const size = (location: Sized) =>
    sizes.get(location) ?? DEFAULT_SIZE[location];
  const remember =
    (locations: readonly (Sized | undefined)[]) => (measured: number[]) => {
      locations.forEach((location, index) => {
        const value = measured[index];
        if (location && value && value > 0) {
          sizes.set(location, Math.round(value));
        }
      });
    };

  return (
    <div className="twigo-workbench relative flex h-full bg-shell">
      <Allotment
        className="min-w-0 flex-1"
        proportionalLayout={false}
        onDragEnd={remember(["sidebar"])}
      >
        <Allotment.Pane
          minSize={200}
          preferredSize={size("sidebar")}
          visible={sideBar.shown}
        >
          {sideBar.shown && <SideBarArea />}
        </Allotment.Pane>
        <Allotment.Pane minSize={320} priority={LayoutPriority.High}>
          <div className="relative h-full">
            <Allotment
              key={space?.id}
              ref={split}
              vertical
              proportionalLayout={false}
              onChange={([, measured]) => {
                const height = Math.round(measured ?? 0);
                setPanelHeight(height);
                const shown = height > 0;
                if (dragging.current && space && shown !== panel) {
                  spaces.setPanel(
                    space.id,
                    shown
                      ? { visible: true, maximized: false }
                      : { visible: false },
                  );
                }
              }}
              onDragStart={() => {
                dragging.current = true;
              }}
              onDragEnd={(measured) => {
                dragging.current = false;
                if (!maximized) remember([undefined, "panel"])(measured);
              }}
              onReset={() => {
                sizes.set("panel", DEFAULT_SIZE.panel);
                split.current?.resize([0, DEFAULT_SIZE.panel]);
              }}
            >
              <Allotment.Pane
                minSize={120}
                priority={LayoutPriority.High}
                visible={!maximized}
              >
                <PanelBoundary
                  label="Editor area"
                  {...(!maximized && { fallback: crashedAtTop })}
                >
                  <EditorArea atTop={!maximized} docks={docks} />
                </PanelBoundary>
              </Allotment.Pane>
              <Allotment.Pane
                minSize={80}
                preferredSize={size("panel")}
                visible={panel}
                snap
              >
                <PanelBoundary
                  label="Panel"
                  {...(maximized && { fallback: crashedAtTop })}
                >
                  <PanelArea docks={docks} />
                </PanelBoundary>
              </Allotment.Pane>
            </Allotment>
            {!sideBar.shown && (
              <PanelBoundary
                label="Sign in"
                fallback={(crash) => (
                  <PartCrash
                    crash={crash}
                    className={cn(FLOATING, "h-7 px-3.5")}
                  />
                )}
              >
                <SignInPanel
                  className={cn(FLOATING, "w-96 max-w-[calc(100%-1rem)] p-3")}
                />
              </PanelBoundary>
            )}
          </div>
        </Allotment.Pane>
      </Allotment>
      <PanelBoundary label="Announcer" fallback={() => null}>
        <Announcer />
      </PanelBoundary>
      <ChordHint />
      <QuickAccessWidget />
      <ReviewDialog />
      <TrustDialog />
      <ConfirmHost />
      <AgentsHost />
      <ApprovalHost />
      <ReportDialog />
      <Toaster clearance={maximized ? 0 : panelHeight} ceiling={TOP_ROW} />
    </div>
  );
}
