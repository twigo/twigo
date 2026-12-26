import { listQuery } from "@twigo/protocol";
import {
  useChanges,
  useWorkbench,
  type Folds,
  type Place,
  type Places,
} from "@twigo/workbench";
import { HEALTH_COLUMN } from "../columns";
import { servedAs, useResources } from "../discovery";
import { iconKey, KIND_ICONS } from "../kinds";
import { readColumns } from "../list/measures";
import type { ListServices } from "../services";
import { listUri, parseListUri } from "../uri";
import type { Counted } from "./live";
import { countable, isCounted, openTally, tallyNumbers } from "./numbers";
import { useWanted } from "./wanted";

/** The lists the person pinned to a space, each with what it holds of its own filters. */
export function pinnedPlaces(services: ListServices) {
  const { pinned, discovery, presets, measures, statuses, live, extensions } =
    services;
  return function usePinnedPlaces(space: string, folds: Folds): Places {
    const { spaces } = useWorkbench();
    useChanges(pinned.changes);
    useChanges(presets.changes);
    useChanges(measures.changes);
    useChanges(statuses.changes);
    useChanges(extensions.changes);
    const resources = useResources(discovery, space);
    const pins = pinned.list(space);
    const open = folds.isOpen("pinned", true);
    const served = resources.state === "ready" ? resources.value : [];
    const counted: Counted[] = [];
    for (const { uri } of open ? pins : []) {
      const input = parseListUri(uri);
      const resource = input && servedAs(served, input.gvr);
      if (!input || !resource || !countable(input.gvr)) continue;
      const namespaces = input.namespaces ?? spaces.state(space).namespaces;
      if (!isCounted(resource.namespaced, namespaces)) continue;
      const text = input.text ?? "";
      counted.push({
        id: uri,
        query: listQuery({
          space,
          gvr: input.gvr,
          namespaced: resource.namespaced,
          namespaces: resource.namespaced ? [...namespaces] : [],
          labelSelector: input.labels ?? null,
          text: text === "" ? null : text,
          columns: readColumns(
            input.gvr,
            presets.get(input.gvr),
            measures.get(space, input.gvr),
            text,
          ),
          countBy: HEALTH_COLUMN,
        }),
      });
    }
    useWanted(live, space, counted);
    if (pins.length === 0) return { groups: [] };
    return {
      groups: [
        {
          id: "pinned",
          caption: "Pinned",
          open,
          places: pins.map(({ uri, title, detail }): Place => {
            const input = parseListUri(uri);
            const gvr = input?.gvr;
            // The title the pin was made with stands until the kind's own is known.
            const resource =
              input && extensions.current && servedAs(served, input.gvr);
            const label = resource
              ? extensions.title(resource.gvr, resource.kind)
              : title;
            const list = counted.find(({ id }) => id === uri);
            const tally =
              gvr &&
              ((uri === listUri({ space, gvr })
                ? openTally(statuses, uri, spaces.state(space).namespaces)
                : undefined) ??
                (list && live.get(space, list)));
            return {
              uri,
              label,
              ...(detail && { detail }),
              icon: (gvr && KIND_ICONS[iconKey(gvr)]) ?? label.charAt(0),
              ...(tally && {
                numbers: tallyNumbers(gvr, tally, input.health),
              }),
            };
          }),
        },
      ],
    };
  };
}
