import {
  refusal,
  type Attention,
  type PodsJoin,
  type ValueCount,
} from "@twigo/protocol";

/** `1 pod`, `2 pods`: the unit by its count. */
export function unit(count: number, one: string, many: string): string {
  return count === 1 ? one : many;
}

/** At most this many of the Statuses the waiting pods print are named. */
const NAMED_STATUSES = 3;

/** `Pending, ContainerCreating or Terminating`, the commonest first, then how many more there are. */
export function statusesOf(statuses: readonly ValueCount[]): string {
  const named = [...statuses]
    .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value))
    .map(({ value }) => value);
  const more = named.length - NAMED_STATUSES;
  const words = named.slice(0, NAMED_STATUSES);
  if (more > 0)
    words.push(`${String(more)} other ${unit(more, "Status", "Statuses")}`);
  const last = words.pop();
  return words.length > 0
    ? `${words.join(", ")} or ${last ?? ""}`
    : (last ?? "");
}

/** A regex text filter that keeps the cells that read exactly `text`, in any case. */
export function exactly(text: string): string {
  return `/^${text.replace(/[\\^$.|?*+()[\]{}]/g, "\\$&")}$/`;
}

/** What the home and quick access say where the causes leave something out. */
const PODS_NOT_LISTED = "Failing pods are not listed: ";
const PAST_SHARE =
  "the scope reads more namespaces than its share of the cluster's watches.";
export const NOT_LISTED_YET = "Not listed yet.";
export const STILL_LISTING = "Still listing, more may follow.";

export type PodsUnread = Exclude<PodsJoin, { state: "read" }>;

/**
 * What leads the sentence about the pods that were not read: the whole
 * sentence where the scope is past its share, else the lead of the error
 * that says why.
 */
export function unreadLead(joined: PodsUnread): string {
  switch (joined.state) {
    case "pastShare":
      return `${PODS_NOT_LISTED}${PAST_SHARE}`;
    case "refused":
      return PODS_NOT_LISTED;
    case "refusedIn":
      return `Failing pods of ${joined.namespaces.join(", ")} are not listed: `;
  }
}

/**
 * Why the pods were not read, which the home and quick access say beside the
 * item's own status: none where they were read, or where the status was
 * refused with the same error, as when the cluster refuses the credentials,
 * since the status's refusal is the wider fact.
 */
export function podsUnread({
  joined,
  status,
}: Attention): PodsUnread | undefined {
  if (joined.state === "read") return undefined;
  if (joined.state === "pastShare") return joined;
  const own = refusal(status);
  return own?.code === joined.error.code && own.message === joined.error.message
    ? undefined
    : joined;
}
