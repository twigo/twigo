import type { ExtensionKind } from "@twigo/protocol";

/** Something an extension's actions may write: the change of a kind's objects, or new ones of a kind. */
export interface Allowed {
  readonly verb: "change" | "create";
  readonly group: string;
  readonly kind: string;
  /** The titles of the actions that do it, each once. */
  readonly actions: readonly string[];
}

/** What the extension may write, each once, in the order of its actions. */
export function allowedBy(kinds: readonly ExtensionKind[]): Allowed[] {
  const allowed = new Map<string, Allowed>();
  for (const spoken of kinds) {
    for (const { title, writes } of spoken.actions) {
      const made = writes.what === "create";
      const verb = made ? "create" : "change";
      const { group, kind } = made ? writes : spoken;
      const key = `${verb} ${group}/${kind}`;
      const actions = allowed.get(key)?.actions ?? [];
      allowed.set(key, {
        verb,
        group,
        kind,
        actions: actions.includes(title) ? actions : [...actions, title],
      });
    }
  }
  return [...allowed.values()];
}

/** What `newer` may write that `installed` may not. */
export function addedBy(
  installed: readonly ExtensionKind[],
  newer: readonly ExtensionKind[],
): Allowed[] {
  const had = new Set(
    allowedBy(installed).map(
      ({ verb, group, kind }) => `${verb} ${group}/${kind}`,
    ),
  );
  return allowedBy(newer).filter(
    ({ verb, group, kind }) => !had.has(`${verb} ${group}/${kind}`),
  );
}
