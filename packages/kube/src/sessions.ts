import type { Workbench } from "@twigo/workbench";
import type { DebugTabs } from "./debug/tabs";
import type { ExecTabs } from "./exec/tabs";
import type { LogsTabs } from "./logs/state";
import type { TerminalTabs } from "./terminal/tabs";

/** The sessions of a space, shells, terminals and logs alike, end with a closed cluster as closing their tabs ends them. */
export function registerSessions(
  workbench: Workbench,
  tabs: {
    readonly logs: LogsTabs;
    readonly shells: ExecTabs;
    readonly debugs: DebugTabs;
    readonly terminals: TerminalTabs;
  },
): void {
  workbench.spaces.onClose((space) => {
    for (const uri of tabs.logs.uris(space)) tabs.logs.closed(uri);
    for (const kind of [tabs.shells, tabs.debugs, tabs.terminals]) {
      for (const [uri, tab] of kind.list()) {
        if (tab.input.space === space) kind.closed(uri);
      }
    }
  });
}
