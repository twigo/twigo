import { useEffect, useState } from "react";
import {
  listQuery,
  type CountedKind,
  type Gvr,
  type Resource,
} from "@twigo/protocol";
import {
  isClusterFailure,
  useChanges,
  useWorkbench,
  type Folds,
  type Place,
  type PlaceNumbers,
  type Places,
} from "@twigo/workbench";
import { HEALTH_COLUMN } from "../columns";
import { useResources } from "../discovery";
import { iconKey, KIND_ICONS, kindKey, NODES, PODS, sections } from "../kinds";
import type { ListServices } from "../services";
import { listUri } from "../uri";
import { ViewStatus } from "../ViewStatus";
import { ALWAYS_LIVE, WORKLOAD_LIVE, type Counted } from "./live";
import { countable, isCounted, openTally, tallyNumbers } from "./numbers";
import { useWanted } from "./wanted";

/** The sections that start folded; the others start open. */
const FOLDED: ReadonlySet<string> = new Set(["storage", "access"]);

/** Past this many custom kinds they come by their API groups, each folded. */
const FLAT_CUSTOM = 10;

/** How long a group of kinds waits for its first numbers before its rows show without them. */
const FIRST_NUMBERS_MS = 1_000;

/** The captions that say how many fail while folded, each by the kind that counts every trouble under it once. */
const TROUBLE: Readonly<Record<string, Gvr>> = {
  workloads: PODS,
  cluster: NODES,
};

/** Every kind a space's cluster serves, under the captions of its sections, with how many there are and how many fail. */
export function kindPlaces(services: ListServices) {
  const { discovery, statuses, live, totals, extensions } = services;
  return function useKindPlaces(space: string, folds: Folds): Places {
    const { spaces } = useWorkbench();
    useChanges(spaces.changes);
    useChanges(statuses.changes);
    useChanges(extensions.changes);
    const resources = useResources(discovery, space);
    // No kind shows before the extensions have said where it stands.
    const ready =
      resources.state === "ready" && extensions.current !== undefined;
    const served = ready ? resources.value : [];
    const { namespaces } = spaces.state(space);
    const captions = sections(served, extensions.places).map(
      ({ id, title, items, groups }) => {
        const kinds = [...items, ...groups.flatMap((group) => group.items)];
        const grouped = groups.length > 0 && kinds.length > FLAT_CUSTOM;
        return {
          id,
          title,
          open: folds.isOpen(id, !FOLDED.has(id)),
          kinds: grouped ? [] : kinds,
          groups: (grouped ? groups : []).map((group) => ({
            ...group,
            open: folds.isOpen(group.id, false),
          })),
        };
      },
    );
    /** The captions and API groups whose rows show, each with its kinds. */
    const open = captions.flatMap((caption) =>
      caption.open
        ? [
            { id: caption.id, kinds: caption.kinds },
            ...caption.groups
              .filter((group) => group.open)
              .map((group) => ({ id: group.id, kinds: group.items })),
          ]
        : [],
    );
    const workloads = open.some(({ id }) => id === "workloads");
    const liveKinds = [...ALWAYS_LIVE, ...(workloads ? WORKLOAD_LIVE : [])];
    const isLive = (gvr: Gvr) => liveKinds.includes(kindKey(gvr));
    const lists: Counted[] = served
      .filter(
        ({ gvr, namespaced }) =>
          isLive(gvr) && isCounted(namespaced, namespaces),
      )
      .map(({ gvr, namespaced }) => ({
        id: kindKey(gvr),
        query: listQuery({
          space,
          gvr,
          namespaced,
          namespaces: namespaced ? [...namespaces] : [],
          countBy: HEALTH_COLUMN,
        }),
      }));
    const others: CountedKind[] = open
      .flatMap(({ kinds }) => kinds)
      .filter(
        ({ gvr, namespaced }) =>
          isCounted(namespaced, namespaces) && !isLive(gvr) && countable(gvr),
      )
      .map(({ gvr, namespaced }) => ({ gvr, namespaced }));
    useWanted(live, space, lists);
    useEffect(() => {
      for (const kind of others) {
        const uri = listUri({ space, gvr: kind.gvr });
        const said = openTally(statuses, uri, namespaces);
        if (said && !said.stale) totals.learn(space, kind, said.total);
      }
    });
    useWanted(totals, space, others);
    const answered = ({ gvr, namespaced }: Resource) => {
      if (!isCounted(namespaced, namespaces)) return true;
      if (isLive(gvr)) return live.answered(space, kindKey(gvr));
      return !countable(gvr) || totals.answered(space, gvr);
    };
    const rows = useShownGroups(
      totals.shown,
      space,
      ready,
      open.map(({ id, kinds }) => ({ id, answered: kinds.every(answered) })),
      lists.every(({ id }) => live.answered(space, id)),
    );

    const tallyOf = (gvr: Gvr) => {
      const list = lists.find(({ id }) => id === kindKey(gvr));
      const tally =
        openTally(statuses, listUri({ space, gvr }), namespaces) ??
        (list && live.get(space, list));
      return tally && tallyNumbers(gvr, tally);
    };
    const numbersOf = (resource: Resource) =>
      tallyOf(resource.gvr) ??
      (isCounted(resource.namespaced, namespaces)
        ? totals.get(space, resource)
        : undefined);
    const placeOf = (resource: Resource): Place => {
      const title = extensions.title(resource.gvr, resource.kind);
      const numbers = numbersOf(resource);
      return {
        uri: listUri({ space, gvr: resource.gvr }),
        label: title,
        icon: KIND_ICONS[iconKey(resource.gvr)] ?? title.charAt(0),
        hint: `:${resource.shortNames[0] ?? resource.gvr.resource}`,
        ...(numbers && { numbers }),
      };
    };
    const failingOf = (caption: string): PlaceNumbers | undefined => {
      const gvr = TROUBLE[caption];
      const { marked, stale = false } = (gvr && tallyOf(gvr)) ?? {};
      return marked?.tone === "error"
        ? { marked, ...(stale && { stale }) }
        : undefined;
    };

    if (resources.state === "failed") {
      // The line over the cluster's views says what keeps every request from it.
      if (isClusterFailure(resources.error.code)) return { groups: [] };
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
    }
    if (resources.state === "loading" || !rows)
      return { groups: [], loading: true };
    const placesOf = (id: string, open: boolean, kinds: readonly Resource[]) =>
      open && !rows.has(id) ? [] : kinds.map(placeOf);
    return {
      groups: captions.map(({ id, title, open, kinds, groups }) => {
        const failing = failingOf(id);
        return {
          id,
          caption: title,
          open,
          ...(failing && { numbers: failing }),
          foldsEmpty: true,
          places: placesOf(id, open, kinds),
          ...(groups.length > 0 && {
            groups: groups.map((group) => ({
              id: group.id,
              caption: group.title,
              open: group.open,
              places: placesOf(group.id, open && group.open, group.items),
            })),
          }),
        };
      }),
    };
  };
}

/**
 * The groups whose rows may show, none until the first ones do. An open group
 * waits for its first numbers, for a second at most, so that a row that folds
 * as empty does not show only to leave; those waiting show together, and a
 * group shown once does not wait again while the space keeps its resources,
 * which it loses as its context reaches another cluster.
 */
function useShownGroups(
  before: Map<string, ReadonlySet<string>>,
  space: string,
  ready: boolean,
  open: readonly { readonly id: string; readonly answered: boolean }[],
  firstAnswered: boolean,
): ReadonlySet<string> | undefined {
  const [shown, setShown] = useState(() => before.get(space));
  const [expired, setExpired] = useState(false);
  useEffect(() => {
    if (shown) before.set(space, shown);
  }, [before, space, shown]);
  const waiting = open.filter(({ id }) => !shown?.has(id));
  const due = ready && (!shown || waiting.length > 0);
  const answered =
    waiting.every((group) => group.answered) && (!!shown || firstAnswered);
  if (due && (answered || expired)) {
    setShown(new Set([...(shown ?? []), ...waiting.map(({ id }) => id)]));
    setExpired(false);
  } else if (!ready && shown) {
    setShown(undefined);
  }
  const pending = due && !answered;
  useEffect(() => {
    if (!pending) return;
    const timer = setTimeout(() => {
      setExpired(true);
    }, FIRST_NUMBERS_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [pending]);
  return shown;
}
