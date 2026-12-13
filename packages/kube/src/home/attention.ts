/** `1 pod`, `2 pods`: the unit by its count. */
export function unit(count: number, one: string, many: string): string {
  return count === 1 ? one : many;
}

/** A regex text filter that keeps the cells that read exactly `text`, in any case. */
export function exactly(text: string): string {
  return `/^${text.replace(/[\\^$.|?*+()[\]{}]/g, "\\$&")}$/`;
}
