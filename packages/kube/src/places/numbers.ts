import { isHelmList, showsRows, type Gvr } from "@twigo/protocol";
import type { PlaceNumbers, Workbench } from "@twigo/workbench";
import { byHealth, HEALTH, statusColumn, type Health } from "../columns";
import { kindKey, PODS } from "../kinds";
import type { ListStatuses } from "../list/listStatus";
import type { ListServices } from "../services";
import { listUri } from "../uri";
import type { Read, Tally } from "./live";

/** A scope of more namespaces than this counts no namespaced kind: each would cost a request a namespace. */
const MAX_NAMESPACES = 10;

/** Whether a kind is counted in a scope: one of the cluster itself costs a request whatever the scope is. */
export const isCounted = (namespaced: boolean, namespaces: readonly string[]) =>
  !namespaced || namespaces.length <= MAX_NAMESPACES;

/** Kinds never counted while their list is closed: a list of Secrets a minute is noise in a cluster's audit log, and releases are Secrets. */
export const countable = (gvr: Gvr) =>
  kindKey(gvr) !== "/secrets" && !isHelmList(gvr);

/**
 * What the open list of `uri` says, while its rows are all of its kind in
 * `namespaces`: it stands over what the side bar reads itself, so that the
 * two never disagree. Its rows, and so its numbers, are of the scope before
 * until a new scope's first batch.
 */
export function openTally(
  statuses: ListStatuses,
  uri: string,
  namespaces: readonly string[],
): Read | undefined {
  const list = statuses.get(uri);
  if (!list?.query || list.query.text || !showsRows(list.status))
    return undefined;
  // A picked health hides rows, but not from the counts.
  const total = list.query.values
    ? list.counts.reduce((sum, { count }) => sum + count, 0)
    : list.total;
  return {
    total,
    counts: list.counts,
    stale:
      list.query.namespaced &&
      JSON.stringify(list.query.namespaces) !== JSON.stringify(namespaces),
  };
}

/**
 * A tally as its row says it: how many fail in red, else how many wait in
 * amber, then how many there are. A list narrowed to a health says only how
 * many of it, a 0 where it has none.
 */
export function tallyNumbers(
  gvr: Gvr,
  { total, counts, stale }: Read,
  narrowed?: Health,
): PlaceNumbers {
  const column = statusColumn(gvr);
  const by = column === undefined ? undefined : byHealth(gvr, column, counts);
  const marked = (narrowed ? [narrowed] : (["error", "warn"] as const))
    .map((health) => ({
      tone: health,
      count: by?.[health].count ?? 0,
      word: HEALTH[health].name,
    }))
    .find(({ count }) => count > 0);
  return {
    ...(marked && { marked }),
    ...(!narrowed ? { total } : !marked && { total: 0 }),
    ...(stale && { stale }),
  };
}

/** The pods of a space as the row of Pods counts them: none while the side bar is hidden, or of a space that does not show. */
export function shownPods(
  { sideBar, spaces }: Pick<Workbench, "sideBar" | "spaces">,
  { statuses, live }: Pick<ListServices, "statuses" | "live">,
  space: string,
): Tally | undefined {
  if (!sideBar.shown || spaces.active?.id !== space) return undefined;
  const { namespaces } = spaces.state(space);
  return (
    openTally(statuses, listUri({ space, gvr: PODS }), namespaces) ??
    (isCounted(true, namespaces) ? live.last(space, kindKey(PODS)) : undefined)
  );
}
