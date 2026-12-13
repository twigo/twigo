import { refusal, type Attention, type PodsJoin } from "@twigo/protocol";

/** `1 pod`, `2 pods`: the unit by its count. */
export function unit(count: number, one: string, many: string): string {
  return count === 1 ? one : many;
}

/** A regex text filter that keeps the cells that read exactly `text`, in any case. */
export function exactly(text: string): string {
  return `/^${text.replace(/[\\^$.|?*+()[\]{}]/g, "\\$&")}$/`;
}

/** What the home and quick access say where the causes leave something out. */
export const PODS_NOT_LISTED = "Failing pods are not listed: ";
export function podsNotListedIn(namespaces: readonly string[]): string {
  return `Failing pods of ${namespaces.join(", ")} are not listed: `;
}
export const PAST_SHARE =
  "the scope reads more namespaces than its share of the cluster's watches.";
export const NOT_LISTED_YET = "Not listed yet.";
export const STILL_LISTING = "Still listing, more may follow.";

export type PodsUnread = Exclude<PodsJoin, { state: "read" }>;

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
