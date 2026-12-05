import { useEffect, useRef, useState } from "react";
import { Allotment, LayoutPriority, type AllotmentHandle } from "allotment";
import { Toaster } from "@twigo/ui";
import { QuickAccessWidget } from "../quickaccess/QuickAccessWidget";
import { useChanges, useWorkbench } from "../react";
import type { Location, SideBar } from "../views/registry";
import { ReviewDialog, TrustDialog } from "./credentials/TrustDialog";
import { AgentsHost } from "../agents/AgentsHost";
import { ApprovalHost } from "../approvals/ApprovalHost";
import { ReportDialog } from "../report/ReportDialog";
import { ConfirmHost } from "../operations/ConfirmHost";
import { EditorArea } from "./EditorArea";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { PanelArea } from "./PanelArea";
import { PartView } from "./PartView";
import { sideBarShown } from "./sideBarShown";
import { SpaceRail } from "./SpaceRail";
import { StatusBar } from "./StatusBar";
import { TitleBar } from "./TitleBar";
import { UnlockBanner } from "./UnlockBanner";

// TitleBar's h-9, which Shell.test.tsx holds it to.
const TITLE_BAR = 36;

const DEFAULT_SIZE: Readonly<Record<Location, number>> = {
  sidebar: 260,
  panel: 340,
  secondary: 300,
};

/**
 * The parts of ARCHITECTURE 4.1. Visibility belongs to the active space, so
 * the split views remount with it; sizes are the app's.
 */
export function Shell() {
  const workbench = useWorkbench();
  const { spaces, sizes, keybindings, views } = workbench;
  useChanges(spaces.changes);
  useChanges(sizes.changes);
  useChanges(views.changes);
  const [panelHeight, setPanelHeight] = useState(0);
  const split = useRef<AllotmentHandle>(null);
  const dragging = useRef(false);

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
  const parts = space ? spaces.state(space.id).parts : undefined;
  const shown = (location: SideBar) => sideBarShown(workbench, location);
  const panel = parts?.panel.visible ?? false;
  const maximized = panel && (parts?.panel.maximized ?? false);
  const size = (location: Location) =>
    sizes.get(location) ?? DEFAULT_SIZE[location];
  const remember =
    (locations: readonly (Location | undefined)[]) => (measured: number[]) => {
      locations.forEach((location, index) => {
        const value = measured[index];
        if (location && value && value > 0) {
          sizes.set(location, Math.round(value));
        }
      });
    };

  return (
    <div className="twigo-workbench flex h-full flex-col bg-shell">
      <PanelBoundary
        label="Title bar"
        fallback={(crash) => (
          <div
            data-tauri-drag-region
            className="flex h-9 shrink-0 items-center border-b border-border bg-shell pl-[92px]"
          >
            <PartCrash crash={crash} />
          </div>
        )}
      >
        <TitleBar />
      </PanelBoundary>
      <UnlockBanner />
      <div className="flex min-h-0 flex-1">
        <PanelBoundary
          label="Space rail"
          fallback={(crash) => (
            <PartCrash
              crash={crash}
              iconOnly
              className="w-12 flex-col border-r border-border bg-shell py-2"
            />
          )}
        >
          <SpaceRail />
        </PanelBoundary>
        <Allotment
          key={space?.id}
          className="min-w-0 flex-1"
          proportionalLayout={false}
          onDragEnd={remember(["sidebar", undefined, "secondary"])}
        >
          <Allotment.Pane
            minSize={170}
            preferredSize={size("sidebar")}
            visible={shown("sidebar")}
          >
            <PartView location="sidebar" />
          </Allotment.Pane>
          <Allotment.Pane minSize={320} priority={LayoutPriority.High}>
            <Allotment
              ref={split}
              vertical
              proportionalLayout={false}
              onChange={([, measured]) => {
                const height = Math.round(measured ?? 0);
                setPanelHeight(height);
                const shown = height > 0;
                if (dragging.current && space && shown !== panel) {
                  spaces.setPart(
                    space.id,
                    "panel",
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
                <PanelBoundary label="Editor area">
                  <EditorArea />
                </PanelBoundary>
              </Allotment.Pane>
              <Allotment.Pane
                minSize={80}
                preferredSize={size("panel")}
                visible={panel}
                snap
              >
                <PanelBoundary label="Panel">
                  <PanelArea />
                </PanelBoundary>
              </Allotment.Pane>
            </Allotment>
          </Allotment.Pane>
          <Allotment.Pane
            minSize={200}
            preferredSize={size("secondary")}
            visible={shown("secondary")}
          >
            <PartView location="secondary" />
          </Allotment.Pane>
        </Allotment>
      </div>
      <PanelBoundary
        label="Status bar"
        fallback={(crash) => (
          <PartCrash
            crash={crash}
            className="h-6 border-t border-border bg-shell px-2"
          />
        )}
      >
        <StatusBar />
      </PanelBoundary>
      <QuickAccessWidget />
      <ReviewDialog />
      <TrustDialog />
      <ConfirmHost />
      <AgentsHost />
      <ApprovalHost />
      <ReportDialog />
      <Toaster clearance={maximized ? 0 : panelHeight} ceiling={TITLE_BAR} />
    </div>
  );
}
