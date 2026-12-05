export const ALL_NAMESPACES = "All namespaces";

/** A namespace's name is an RFC 1123 label. */
export const NAMESPACE = /^[a-z0-9]([-a-z0-9]{0,61}[a-z0-9])?$/;

/** A scope as it is written wherever it is kept: sorted and with no name twice, so one set is one list URI. */
export function scopeNames(names: readonly string[]): string[] {
  return [...new Set(names)].sort();
}

/**
 * What a scope says: its first name and how many follow it, those two as a
 * chip prints them and named as its control is, every name in one line, and
 * that line as a tooltip says it.
 */
export function scopeWords(namespaces: readonly string[]): {
  readonly name: string;
  readonly more: number;
  readonly shown: string;
  readonly label: string;
  readonly all: string;
  readonly tooltip: string;
} {
  const [first, ...rest] = namespaces;
  if (first === undefined) {
    return {
      name: ALL_NAMESPACES,
      more: 0,
      shown: ALL_NAMESPACES,
      label: ALL_NAMESPACES,
      all: ALL_NAMESPACES,
      tooltip: ALL_NAMESPACES,
    };
  }
  const all = namespaces.join(", ");
  const shown = rest.length === 0 ? first : `${first} +${String(rest.length)}`;
  const noun = rest.length === 0 ? "Namespace" : "Namespaces";
  return {
    name: first,
    more: rest.length,
    shown,
    label: `${noun}: ${shown}`,
    all,
    tooltip: `${noun}: ${all}`,
  };
}
