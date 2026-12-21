import { House, ShipWheel } from "lucide-react";
import { HELM_RELEASES, type Resource } from "@twigo/protocol";
import {
  useChanges,
  type Folds,
  type Place,
  type PlaceGroup,
  type Places,
  type Workbench,
} from "@twigo/workbench";
import { useResources } from "../discovery";
import { iconKey, KIND_ICONS, pluralTitle, sections } from "../kinds";
import type { ListServices } from "../services";
import { homeUri, listUri, parseListUri } from "../uri";
import { ViewStatus } from "../ViewStatus";

/** The sections that start folded; the others start open. */
const FOLDED: ReadonlySet<string> = new Set(["storage", "access"]);

/** Past this many custom kinds they come by their API groups, each folded. */
const FLAT_CUSTOM = 10;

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
    usePlaces: releasePlaces,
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

function releasePlaces(space: string): Places {
  return {
    groups: [
      {
        id: "releases",
        places: [
          {
            uri: listUri({ space, gvr: HELM_RELEASES }),
            label: "Helm releases",
            icon: ShipWheel,
            hint: ":helm",
          },
        ],
      },
    ],
  };
}

function pinnedPlaces({ pinned }: ListServices) {
  return function usePinnedPlaces(space: string, folds: Folds): Places {
    useChanges(pinned.changes);
    const pins = pinned.list(space);
    if (pins.length === 0) return { groups: [] };
    return {
      groups: [
        {
          id: "pinned",
          caption: "Pinned",
          open: folds.isOpen("pinned", true),
          places: pins.map(({ uri, title, detail }): Place => {
            const gvr = parseListUri(uri)?.gvr;
            return {
              uri,
              label: title,
              ...(detail && { detail }),
              icon: (gvr && KIND_ICONS[iconKey(gvr)]) ?? title.charAt(0),
            };
          }),
        },
      ],
    };
  };
}

function kindPlaces({ discovery }: ListServices) {
  return function useKindPlaces(space: string, folds: Folds): Places {
    const resources = useResources(discovery, space);
    switch (resources.state) {
      case "loading":
        return { groups: [], loading: true };
      case "failed":
        return {
          groups: [],
          notice: (
            <ViewStatus
              status={{ state: "error", error: resources.error }}
              what="resources"
              inline
            />
          ),
        };
      case "ready":
        return { groups: kindGroups(space, resources.value, folds) };
    }
  };
}

function kindGroups(
  space: string,
  resources: readonly Resource[],
  folds: Folds,
): PlaceGroup[] {
  const placeOf = (resource: Resource): Place => {
    const title = pluralTitle(resource.kind, resource.gvr.resource);
    return {
      uri: listUri({ space, gvr: resource.gvr }),
      label: title,
      icon: KIND_ICONS[iconKey(resource.gvr)] ?? title.charAt(0),
      hint: `:${resource.shortNames[0] ?? resource.gvr.resource}`,
    };
  };
  return sections(resources).map(({ id, title, items, groups }) => {
    const kinds = [...items, ...groups.flatMap((group) => group.items)];
    const grouped = groups.length > 0 && kinds.length > FLAT_CUSTOM;
    return {
      id,
      caption: title,
      open: folds.isOpen(id, !FOLDED.has(id)),
      places: grouped ? [] : kinds.map(placeOf),
      ...(grouped && {
        groups: groups.map((group) => ({
          id: group.id,
          caption: group.title,
          open: folds.isOpen(group.id, false),
          places: group.items.map(placeOf),
        })),
      }),
    };
  });
}
