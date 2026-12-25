import { useChanges, useWorkbench } from "../react";
import type { Workbench } from "../services";
import { troubleOf, type ClusterTrouble } from "./trouble";

/** What keeps every request from a space's cluster, while it is the active one. */
export function clusterTrouble(
  {
    spaces,
    spaceStatus,
    credentials,
    catalog,
  }: Pick<Workbench, "spaces" | "spaceStatus" | "credentials" | "catalog">,
  space: string | undefined,
): ClusterTrouble | undefined {
  const active = spaces.active;
  if (!active || active.id !== space) return undefined;
  const [first, ...more] = active.contexts;
  const own = more.length === 0 ? first : undefined;
  const followed = own !== undefined && credentials.context === own;
  const { auth, asking } = credentials.forLine;
  return troubleOf({
    auth: followed
      ? credentials.answered
        ? auth
        : undefined
      : { state: "none" },
    asking: followed && asking,
    context: own === undefined ? undefined : catalog.find(own),
    failure: spaceStatus.get(space)?.failure,
  });
}

export function useClusterTrouble(
  space: string | undefined,
): ClusterTrouble | undefined {
  const workbench = useWorkbench();
  useChanges(workbench.spaces.changes);
  useChanges(workbench.spaceStatus.changes);
  useChanges(workbench.credentials.changes);
  useChanges(workbench.catalog.changes);
  return clusterTrouble(workbench, space);
}
