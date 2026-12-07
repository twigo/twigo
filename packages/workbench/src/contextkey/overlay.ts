import type { ContextValue, Lookup } from "./when";

/** `base`, with `values` answering their own keys first: `constructor` and `toString` are no keys. */
export function overlay(
  base: Lookup,
  values: Readonly<Record<string, ContextValue | undefined>>,
): Lookup {
  return (key) =>
    Object.prototype.hasOwnProperty.call(values, key) ? values[key] : base(key);
}
