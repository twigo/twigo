import type { Resource } from "@twigo/protocol";
import { isBuiltIn } from "../kinds";

/**
 * What an event's Object cell speaks of, `pod/web-0`, and its kind among
 * those the cluster serves. The cell names no group, so a built-in kind goes
 * before a custom one of the same name, and two custom ones are neither.
 */
export function spokenOf(resources: readonly Resource[], printed: string) {
  const at = printed.indexOf("/");
  if (at < 0) return undefined;
  const kind = printed.slice(0, at);
  const named = resources.filter(
    (resource) => resource.kind.toLowerCase() === kind,
  );
  const own = named.filter(({ gvr }) => isBuiltIn(gvr));
  const groups = new Set(named.map(({ gvr }) => gvr.group));
  return {
    kind,
    name: printed.slice(at + 1),
    resource: own[0] ?? (groups.size === 1 ? named[0] : undefined),
  };
}
