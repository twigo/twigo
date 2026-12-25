import { House, ShipWheel } from "lucide-react";
import { HELM_RELEASES } from "@twigo/protocol";
import {
  useChanges,
  useWorkbench,
  type Places,
  type Workbench,
} from "@twigo/workbench";
import type { ListServices } from "../services";
import { homeUri, listUri } from "../uri";
import { kindPlaces } from "./kindPlaces";
import { openTally, tallyNumbers } from "./numbers";
import { pinnedPlaces } from "./pinnedPlaces";

/**
 * What the side bar lists of a space's cluster (ARCHITECTURE 4.1): Home, its
 * Helm releases, the lists the person pinned and every kind, each a source of
 * its own. Port forwards register theirs.
 */
export function registerKubePlaces(
  workbench: Workbench,
  services: ListServices,
): void {
  const { views } = workbench;
  views.registerPlaces({ id: "kube.home", order: 100, usePlaces: homePlaces });
  views.registerPlaces({
    id: "kube.releases",
    order: 300,
    usePlaces: releasePlaces(services),
  });
  views.registerPlaces({
    id: "kube.pinned",
    order: 400,
    usePlaces: pinnedPlaces(services),
  });
  views.registerPlaces({
    id: "kube.kinds",
    order: 500,
    usePlaces: kindPlaces(services),
  });
}

function homePlaces(space: string): Places {
  return {
    groups: [
      {
        id: "home",
        places: [{ uri: homeUri({ space }), label: "Home", icon: House }],
      },
    ],
  };
}

function releasePlaces({ statuses }: ListServices) {
  return function useReleasePlaces(space: string): Places {
    const { spaces } = useWorkbench();
    useChanges(spaces.changes);
    useChanges(statuses.changes);
    const uri = listUri({ space, gvr: HELM_RELEASES });
    const tally = openTally(statuses, uri, spaces.state(space).namespaces);
    return {
      groups: [
        {
          id: "releases",
          places: [
            {
              uri,
              label: "Helm releases",
              icon: ShipWheel,
              hint: ":helm",
              ...(tally && { numbers: tallyNumbers(HELM_RELEASES, tally) }),
            },
          ],
        },
      ],
    };
  };
}
