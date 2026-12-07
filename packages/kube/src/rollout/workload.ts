import type { WorkloadRef } from "@twigo/protocol";
import { parseObjectUri } from "../uri";

export function workloadOf(editor: string): WorkloadRef | undefined {
  const input = parseObjectUri(editor);
  return (
    input && {
      space: input.space,
      target: {
        gvr: input.gvr,
        namespaced: input.namespace !== undefined,
        namespace: input.namespace ?? null,
        name: input.name,
      },
    }
  );
}

/** The resource that holds the revisions of the workload at `editor`: a Deployment's ReplicaSets, the ControllerRevisions of the others. */
export function revisionsOf(editor: string): string {
  return parseObjectUri(editor)?.gvr.resource === "deployments"
    ? "replicasets"
    : "controllerrevisions";
}
