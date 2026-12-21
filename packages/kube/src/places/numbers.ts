import { showsRows, type Gvr } from "@twigo/protocol";
import type { PlaceNumbers } from "@twigo/workbench";
import { byHealth, HEALTH, statusColumn, type Health } from "../columns";
import type { ListStatuses } from "../list/listStatus";
import type { Read } from "./live";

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
    stale: JSON.stringify(list.query.namespaces) !== JSON.stringify(namespaces),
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
