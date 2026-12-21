import { ArrowLeftRight } from "lucide-react";
import { useChanges, type Places } from "@twigo/workbench";
import { forwardsUri } from "../uri";
import type { Forwards } from "./service";
import { stateOf } from "./words";

/** The Port forwards row of the side bar (ARCHITECTURE 4.1): how many failed, else how many run. */
export function forwardPlaces(forwards: Forwards) {
  return function useForwardPlaces(space: string): Places {
    useChanges(forwards.changes);
    const running = forwards.running(space);
    const failed = running.filter(
      (forward) => stateOf(forward).tone === "error",
    ).length;
    return {
      groups: [
        {
          id: "forwards",
          places: [
            {
              uri: forwardsUri({ space }),
              label: "Port forwards",
              icon: ArrowLeftRight,
              ...(running.length > 0 && {
                numbers: {
                  marked:
                    failed > 0
                      ? { tone: "error", count: failed, word: "failing" }
                      : { tone: "ok", count: running.length, word: "running" },
                },
              }),
            },
          ],
        },
      ],
    };
  };
}
