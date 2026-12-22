import { useEffect, useState } from "react";
import { House, ShipWheel } from "lucide-react";
import {
  HELM_RELEASES,
  isHelmList,
  listQuery,
  type CountedKind,
  type Gvr,
  type Resource,
} from "@twigo/protocol";
import {
  useChanges,
  useWorkbench,
  type Folds,
  type Place,
  type PlaceNumbers,
  type Places,
  type Workbench,
} from "@twigo/workbench";
import { statusColumn } from "../columns";
import { servedAs, useResources } from "../discovery";
import {
  iconKey,
  KIND_ICONS,
  kindKey,
  NODES,
  PODS,
  pluralTitle,
  sections,
} from "../kinds";
import { readColumns } from "../list/measures";
import type { ListServices } from "../services";
import { homeUri, listUri, parseListUri } from "../uri";
import { ViewStatus } from "../ViewStatus";
import { ALWAYS_LIVE, WORKLOAD_LIVE, type Counted } from "./live";
import { isCounted, openTally, tallyNumbers } from "./numbers";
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

/** Kinds never counted while their list is closed: a list of Secrets a minute is noise in a cluster's audit log, and releases are Secrets. */
const countable = (gvr: Gvr) => kindKey(gvr) !== "/secrets" && !isHelmList(gvr);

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

function pinnedPlaces(services: ListServices) {
  const { pinned, discovery, presets, measures, statuses, live } = services;
  return function usePinnedPlaces(space: string, folds: Folds): Places {
    const { spaces } = useWorkbench();
    useChanges(pinned.changes);
    useChanges(presets.changes);
    useChanges(measures.changes);
    useChanges(statuses.changes);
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
            presets.get(input.gvr).columns,
            measures.get(space, input.gvr),
            text,
          ),
          countBy: statusColumn(input.gvr),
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
            const list = counted.find(({ id }) => id === uri);
            const tally =
              gvr &&
              ((uri === listUri({ space, gvr })
                ? openTally(statuses, uri, spaces.state(space).namespaces)
                : undefined) ??
                (list && live.get(space, list)));
            return {
              uri,
              label: title,
              ...(detail && { detail }),
              icon: (gvr && KIND_ICONS[iconKey(gvr)]) ?? title.charAt(0),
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

function kindPlaces(services: ListServices) {
  const { discovery, statuses, live, totals } = services;
  return function useKindPlaces(space: string, folds: Folds): Places {
    const { spaces } = useWorkbench();
    useChanges(spaces.changes);
    useChanges(statuses.changes);
    const resources = useResources(discovery, space);
    const served = resources.state === "ready" ? resources.value : [];
    const { namespaces } = spaces.state(space);
    const captions = sections(served).map(({ id, title, items, groups }) => {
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
    });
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
    const workloads = captions.some(
      ({ id, open }) => id === "workloads" && open,
    );
    const liveKinds = [...ALWAYS_LIVE, ...(workloads ? WORKLOAD_LIVE : [])];
    const lists: Counted[] = served
      .filter(
        ({ gvr, namespaced }) =>
          liveKinds.includes(kindKey(gvr)) && isCounted(namespaced, namespaces),
      )
      .map(({ gvr, namespaced }) => ({
        id: kindKey(gvr),
        query: listQuery({
          space,
          gvr,
          namespaced,
          namespaces: namespaced ? [...namespaces] : [],
          countBy: statusColumn(gvr),
        }),
      }));
    const isLive = (gvr: Gvr) =>
      ALWAYS_LIVE.includes(kindKey(gvr)) ||
      WORKLOAD_LIVE.includes(kindKey(gvr));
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
      space,
      resources.state === "ready",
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
    const numbersOf = (resource: Resource): PlaceNumbers | undefined => {
      const tallied = tallyOf(resource.gvr);
      if (tallied) return tallied;
      const total = isCounted(resource.namespaced, namespaces)
        ? totals.get(space, resource)
        : undefined;
      return (
        total && { total: total.count, ...(total.stale && { stale: true }) }
      );
    };
    const placeOf = (resource: Resource): Place => {
      const title = pluralTitle(resource.kind, resource.gvr.resource);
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

    if (resources.state === "failed")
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
 * The groups of a space whose rows may show, none until the first ones do. An
 * open group waits for its first numbers, for a second at most, so that a row
 * that folds as empty does not show only to leave; those waiting show
 * together, and a group shown once does not wait again while the space keeps
 * its resources, which it loses as its context reaches another cluster.
 */
function useShownGroups(
  space: string,
  ready: boolean,
  open: readonly { readonly id: string; readonly answered: boolean }[],
  firstAnswered: boolean,
): ReadonlySet<string> | undefined {
  const [shown, setShown] = useState<ReadonlyMap<string, ReadonlySet<string>>>(
    () => new Map(),
  );
  const [expired, setExpired] = useState<string>();
  const passed = shown.get(space);
  const waiting = open.filter(({ id }) => !passed?.has(id));
  const due = ready && (passed === undefined || waiting.length > 0);
  const answered =
    waiting.every((group) => group.answered) &&
    (passed !== undefined || firstAnswered);
  if (due && (answered || expired === space)) {
    const ids = [...(passed ?? []), ...waiting.map(({ id }) => id)];
    setShown(new Map(shown).set(space, new Set(ids)));
    setExpired(undefined);
  } else if (!ready && passed) {
    setShown(new Map([...shown].filter(([id]) => id !== space)));
  }
  const pending = due && !answered;
  useEffect(() => {
    if (!pending) return;
    const timer = setTimeout(() => {
      setExpired(space);
    }, FIRST_NUMBERS_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [pending, space]);
  return passed;
}
