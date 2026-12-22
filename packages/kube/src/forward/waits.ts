import { TriangleAlert } from "lucide-react";
import type { Workbench } from "@twigo/workbench";
import { showForwards } from "./actions";
import type { Forwards } from "./service";
import { forwardTitle, stateOf, targetWords } from "./words";

/** The active space's forwards that failed, while the side bar, whose row says so, is hidden (ARCHITECTURE 4.1). */
export function registerForwardWaits(
  workbench: Workbench,
  forwards: Forwards,
): void {
  const { waits, sideBar, spaces } = workbench;
  waits.register({
    order: 450,
    changes: [forwards.changes, sideBar.changes, spaces.changes],
    waits: () => {
      const space = spaces.active?.id;
      const failed =
        sideBar.shown || space === undefined ? [] : forwards.failed(space);
      const [first, second] = failed;
      if (!first) return [];
      return [
        {
          id: "forwards",
          text: second
            ? `${String(failed.length)} port forwards failed`
            : `Port forward to ${targetWords(first)} failed`,
          icon: TriangleAlert,
          tooltip: failed
            .map(
              (forward) =>
                `${forwardTitle(forward)}: ${stateOf(forward).detail ?? ""}`,
            )
            .join("; "),
          action: {
            label: "Show",
            run: () => {
              showForwards(workbench);
            },
          },
        },
      ];
    },
  });
}
