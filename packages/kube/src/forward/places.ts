import { ArrowLeftRight } from "lucide-react";
import { useChanges, type Places } from "@twigo/workbench";
import { forwardsUri } from "../uri";
import type { Forwards } from "./service";

/** The Port forwards row of the side bar (ARCHITECTURE 4.1): how many failed, else how many reconnect, else how many run. */
export function forwardPlaces(forwards: Forwards) {
  return function useForwardPlaces(space: string): Places {
    useChanges(forwards.changes);
    const running = forwards
      .running(space)
      .filter(({ state }) => state.state !== "failed");
    const reconnecting = running.filter(
      ({ state }) => state.state === "reconnecting",
    );
    const marked = [
      {
        tone: "error",
        count: forwards.failed(space).length,
        word: "failing",
      } as const,
      {
        tone: "warn",
        count: reconnecting.length,
        word: "reconnecting",
      } as const,
      { tone: "ok", count: running.length, word: "running" } as const,
    ].find(({ count }) => count > 0);
    return {
      groups: [
        {
          id: "forwards",
          places: [
            {
              uri: forwardsUri({ space }),
              label: "Port forwards",
              icon: ArrowLeftRight,
              ...(marked && { numbers: { marked } }),
            },
          ],
        },
      ],
    };
  };
}
