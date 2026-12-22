import { X } from "lucide-react";
import { notify } from "@twigo/ui";
import { spaceMark } from "../parts/spaceMark";
import type { Workbench } from "../services";

export const CLOSE_SPACE = "workbench.action.closeSpace";

/**
 * Takes a cluster off the side bar (ARCHITECTURE 4.2), the one a row's menu
 * names or the active one. It keeps what it remembers, so nothing is asked,
 * and one of one context is offered back.
 */
export function registerCloseSpace(workbench: Workbench): void {
  const { commands, menus, spaces } = workbench;
  commands.register({
    id: CLOSE_SPACE,
    title: "Close Cluster",
    category: "Cluster",
    icon: X,
    // The app with none would open the first context's again.
    enablement: "space.count > 1",
    run: async (args) => {
      const space = typeof args === "string" ? spaces.get(args) : spaces.active;
      if (!space) return;
      await spaces.close(space.id);
      const [context, ...more] = space.contexts;
      notify.info(`Closed ${space.name}`, {
        tile: spaceMark(space),
        ...(context !== undefined &&
          more.length === 0 && {
            action: {
              label: "Open Again",
              run: () => {
                spaces.open(context).catch((error: unknown) => {
                  workbench.report(error, "Open Again");
                });
              },
            },
          }),
      });
    },
  });
  menus.append("space/context", { command: CLOSE_SPACE, group: "9_close" });
}
