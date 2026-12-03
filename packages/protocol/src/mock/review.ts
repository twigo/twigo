import type { Access } from "../generated";
import { BOUND } from "./parts";
import RESOURCES from "../testing/fixtures/resources.json";

const READS = ["get", "list", "watch"];

/**
 * Whether the scenario's person may do `access` in `namespace`, as the
 * cluster answers the review (`Core::access_review`): a `viewer` only reads,
 * and a person whose RoleBindings reach some namespaces does anything in
 * them, nothing of a namespaced resource elsewhere or in all namespaces,
 * and of what has no namespace only what lets them list the namespaces they
 * reach, where the scenario says they may. No scenario names an object, so
 * `name` decides nothing.
 */
export function may(
  scenario: string,
  namespace: string | null,
  { verb, group, resource }: Access,
): boolean {
  if (scenario === "viewer") return READS.includes(verb);
  const bound = BOUND[scenario];
  if (bound === undefined) return true;
  const served = RESOURCES.find(
    (candidate) =>
      candidate.gvr.group === group && candidate.gvr.resource === resource,
  );
  if (served?.namespaced === false) {
    return (
      scenario === "rbacNamespaces" &&
      group === "" &&
      resource === "namespaces" &&
      READS.includes(verb)
    );
  }
  return namespace !== null && bound.includes(namespace);
}
