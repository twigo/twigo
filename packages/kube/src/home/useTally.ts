import { useEffect } from "react";
import {
  listQuery,
  showsRows,
  type Gvr,
  type Resource,
  type RowGroup,
  type ValueCount,
} from "@twigo/protocol";
import { useWorkbench, type ErrorLike } from "@twigo/workbench";
import { heldIn, lostIn, useLost, type Connections } from "../connection";
import type { Loaded } from "../discovery";
import { useListView } from "../list/useListView";
import { viewProblem } from "../viewProblem";

/** As many items as a list grouped by its health has closed groups: one a `RowHealth`, and one for no health. */
const HEALTH_GROUPS = 5;

/** A list as the cluster's home counts it, or why it could not. */
export type Tally =
  | { readonly state: "loading" }
  | {
      readonly state: "missing";
      readonly why: string;
      readonly error?: ErrorLike | undefined;
    }
  | {
      readonly state: "counted";
      readonly resource: Resource;
      readonly total: number;
      readonly counts: readonly ValueCount[];
      /** By id, the groups of a list grouped by a column; empty otherwise. */
      readonly groups: ReadonlyMap<string, RowGroup>;
      /** None of its rows come any more: it holds what it read before. */
      readonly stale: boolean;
    };

/**
 * A list's rows and their counts by a column, and with `groupBy` the counts
 * within each of its values, as Rust's query view takes them (ARCHITECTURE
 * 3.4): the window holds at most the closed groups, so no row crosses the
 * IPC. A list the credentials may not read is missing, never 0.
 */
export function useTally(
  connections: Connections,
  space: string,
  resources: Loaded<readonly Resource[]>,
  gvr: Gvr,
  countBy: string,
  namespaces: readonly string[],
  groupBy?: string,
): Tally {
  const { backend, frames } = useWorkbench();
  const resource =
    resources.state === "ready"
      ? resources.value.find(
          (candidate) =>
            candidate.gvr.group === gvr.group &&
            candidate.gvr.resource === gvr.resource,
        )
      : undefined;
  const query =
    resource &&
    listQuery({
      space,
      gvr: resource.gvr,
      namespaced: resource.namespaced,
      namespaces: [...namespaces],
      countBy,
      groupBy: groupBy ? { column: groupBy, closed: true, toggled: [] } : null,
    });
  const { snapshot, setWindow } = useListView(backend, frames, query);
  const holds = heldIn(snapshot);
  useLost(connections, space, lostIn(snapshot, gvr), holds === "live");
  useEffect(() => {
    setWindow(0, groupBy ? HEALTH_GROUPS : 0);
  }, [setWindow, groupBy]);

  const what = gvr.group ? `${gvr.resource}.${gvr.group}` : gvr.resource;
  if (resources.state === "failed")
    return {
      state: "missing",
      why: resources.error.message,
      error: resources.error,
    };
  if (resources.state === "loading") return { state: "loading" };
  if (!resource)
    return { state: "missing", why: `The cluster does not serve ${what}.` };
  if (showsRows(snapshot.status))
    return {
      state: "counted",
      resource,
      total: snapshot.total,
      counts: snapshot.counts,
      groups: snapshot.groups,
      stale: holds === "kept",
    };
  const problem = viewProblem(snapshot.status, what);
  return problem
    ? { state: "missing", why: problem.body, error: problem.error }
    : { state: "loading" };
}
