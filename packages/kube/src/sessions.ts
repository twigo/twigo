import { SquareTerminal } from "lucide-react";
import { useChanges, type Workbench } from "@twigo/workbench";
import type { ExecTabs } from "./exec/tabs";
import type { LogsTabs } from "./logs/state";
import type { TerminalTabs } from "./terminal/tabs";

/**
 * The sessions of a space, shells, terminals and logs alike: the status bar
 * counts those that run on while the panel is hidden, where a click shows the
 * panel, and they end with a closed cluster as closing their tabs ends them.
 */
export function registerSessions(
  workbench: Workbench,
  tabs: {
    readonly logs: LogsTabs;
    readonly shells: ExecTabs;
    readonly terminals: TerminalTabs;
  },
): void {
  const { spaces, views } = workbench;
  spaces.onClose((space) => {
    for (const uri of tabs.logs.uris(space)) tabs.logs.closed(uri);
    for (const kind of [tabs.shells, tabs.terminals]) {
      for (const [uri, tab] of kind.list()) {
        if (tab.input.space === space) kind.closed(uri);
      }
    }
  });
  const live = (space: string): number =>
    tabs.logs.live(space) +
    [tabs.shells, tabs.terminals].reduce(
      (count, kind) =>
        count +
        kind.list().filter(([, tab]) => tab.input.space === space && tab.live)
          .length,
      0,
    );
  views.registerStatusBarItem({
    id: "kube.sessions",
    alignment: "left",
    priority: 175,
    useEntries: () => {
      useChanges(spaces.changes);
      useChanges(tabs.logs.changes);
      useChanges(tabs.shells.changes);
      useChanges(tabs.terminals.changes);
      const space = spaces.active;
      if (!space || spaces.state(space.id).parts.panel.visible) return [];
      const count = live(space.id);
      return count === 0
        ? []
        : [
            {
              id: "sessions",
              text: count === 1 ? "1 session" : `${String(count)} sessions`,
              icon: SquareTerminal,
              tooltip: "Show the panel",
              run: () => {
                spaces.setPart(space.id, "panel", { visible: true });
              },
            },
          ];
    },
  });
}
