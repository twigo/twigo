import { useEffect, useRef } from "react";
import {
  themeLight,
  type DockviewTheme,
  type IDockviewHeaderActionsProps,
} from "dockview-react";
import { PanelBottom } from "lucide-react";
import { ActionBar, EmptyState, InlineActions, KeyHints } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { useTopPlace, type Docks } from "./dockTop";
import { GroupActions, SpaceDock } from "./EditorArea";
import { GroupEnd } from "./TopRowEnd";
import { useInertWhile } from "./useInertWhile";

const THEME: DockviewTheme = {
  ...themeLight,
  className: `${themeLight.className} twigo-dockview twigo-panel`,
  gap: 0,
};

/**
 * The active space's panel: a dockview of its own for sessions opened by
 * URI, such as logs, with tabs and splits, kept per space (ARCHITECTURE
 * 4.1).
 */
export function PanelArea({ docks }: { docks: Docks }) {
  const { spaces, keys, editors } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(editors.changes);
  const space = spaces.active;
  const ref = useRef<HTMLDivElement>(null);
  const panel = space ? spaces.state(space.id).panel : undefined;
  const visible = panel?.visible ?? false;
  const maximized = visible && (panel?.maximized ?? false);
  const occupied = editors.holds("panel");

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    const scope = keys.scope(element);
    scope.set("panelFocus", true);
    return () => {
      scope.dispose();
    };
  }, [keys]);

  useEffect(() => {
    keys.set("panelVisible", visible);
    keys.set("panelMaximized", maximized);
    keys.set("panelHasEditor", occupied);
  }, [keys, visible, maximized, occupied]);

  // The editor area it covers went with the focus, if it held it.
  useEffect(() => {
    if (maximized) editors.keepFocus("panel");
  }, [editors, maximized]);

  useInertWhile(ref, "panel");

  return (
    <section ref={ref} aria-label="Panel" className="h-full min-h-0 bg-panel">
      {space && (
        <SpaceDock
          key={space.id}
          space={space.id}
          area="panel"
          atTop={maximized}
          docks={docks}
          theme={THEME}
          actions={PanelGroupActions}
          watermark={EmptyPanel}
        />
      )}
    </section>
  );
}

/**
 * The active input's own actions in each group, and the panel's
 * (maximize, hide) once, in the group at its top right.
 */
function PanelGroupActions(props: IDockviewHeaderActionsProps) {
  const workbench = useWorkbench();
  useChanges(workbench.menus.changes);
  useChanges(workbench.keys.changes);
  const { corner } = useTopPlace(props.group);
  const lookup = workbench.keys.lookup(null);
  return (
    <GroupActions
      {...props}
      after={
        <>
          {corner && (
            <InlineActions
              actions={workbench.actions("panel/title", lookup).flat()}
            />
          )}
          <GroupEnd group={props.group} />
        </>
      }
    />
  );
}

/** What an empty panel shows: the space it is empty in, what to start in it, and how to hide it. */
function EmptyPanel() {
  const workbench = useWorkbench();
  const { keybindings, keys, menus, spaces } = workbench;
  useChanges(keybindings.changes);
  useChanges(keys.changes);
  useChanges(menus.changes);
  useChanges(spaces.changes);
  const binding = keybindings.primary("workbench.action.togglePanel");
  const name = spaces.active?.contexts.join(" + ");
  return (
    <EmptyState
      icon={PanelBottom}
      title={name === undefined ? "No sessions" : `No sessions in ${name}`}
      className="h-full"
    >
      <ActionBar
        inline
        outlined
        className="mt-1 gap-2"
        actions={workbench.actions("panel/empty", keys.lookup(null))}
      />
      {binding && (
        <KeyHints
          hints={[
            {
              id: "hide",
              keys: keybindings.label(binding.presses),
              label: "Hide the panel",
            },
          ]}
        />
      )}
    </EmptyState>
  );
}
