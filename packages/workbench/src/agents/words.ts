import type { Namespaces } from "@twigo/protocol";

function namespacesWords(namespaces: Namespaces): string {
  if (namespaces === "all") return "every namespace";
  const { only } = namespaces;
  const last = only[only.length - 1];
  if (last === undefined) return "no namespace";
  if (only.length === 1) return `the namespace ${last}`;
  return `the namespaces ${only.slice(0, -1).join(", ")} and ${last}`;
}

export function grantLine(
  label: string,
  context: string,
  namespaces: Namespaces,
  logs: boolean,
): string {
  return `${label} reads ${context}: ${namespacesWords(namespaces)}, ${logs ? "with the pods' logs" : "without logs"}; it never changes anything, and never reads a Secret's values.`;
}
