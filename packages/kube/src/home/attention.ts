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
  "the scope names more namespaces than its share of the cluster's watches.";
export const NOT_LISTED_YET = "Not listed yet.";
export const STILL_LISTING = "Still listing, more may follow.";
