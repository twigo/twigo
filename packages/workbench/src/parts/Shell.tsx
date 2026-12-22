import { useEffect, useRef, useState } from "react";
import { Allotment, LayoutPriority, type AllotmentHandle } from "allotment";
import { Toaster } from "@twigo/ui";
import { QuickAccessWidget } from "../quickaccess/QuickAccessWidget";
import { useChanges, useWorkbench } from "../react";
import { SignInPanel } from "./credentials/SignInPanel";
import { ReviewDialog, TrustDialog } from "./credentials/TrustDialog";
import { AgentsHost } from "../agents/AgentsHost";
import { ApprovalHost } from "../approvals/ApprovalHost";
import { ReportDialog } from "../report/ReportDialog";
import { ConfirmHost } from "../operations/ConfirmHost";
import { Announcer } from "./Announcer";
import { EditorArea } from "./EditorArea";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import { PanelArea } from "./PanelArea";
import { SideBarArea } from "./SideBarArea";
import { TitleBar } from "./TitleBar";
import { UnlockBanner } from "./UnlockBanner";

// TitleBar's h-9, which Shell.test.tsx holds it to.
const TITLE_BAR = 36;

type Sized = "sidebar" | "panel";

const DEFAULT_SIZE: Readonly<Record<Sized, number>> = {
  sidebar: 256,
  panel: 340,
};

/**
 * The parts of ARCHITECTURE 4.1: the side bar beside a column of the title
 * bar and the editor area over the panel, down to the window's lower edge.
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
    <div className="twigo-workbench flex h-full bg-shell">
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
          <div className="flex h-full flex-col">
            <div className="relative shrink-0">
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
                <Announcer />
              </PanelBoundary>
              <PanelBoundary
                label="Sign in"
                fallback={(crash) => (
                  <PartCrash crash={crash} className="h-7 px-3.5" />
                )}
              >
                <SignInPanel />
              </PanelBoundary>
            </div>
            <UnlockBanner />
            <div className="min-h-0 flex-1">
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
            </div>
          </div>
        </Allotment.Pane>
      </Allotment>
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
