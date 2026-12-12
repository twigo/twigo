import type { ReplicaSetPods } from "@twigo/protocol";

/** The pods a ReplicaSet runs or wants: the ones it has ready, the ones it has not, and the ones it has yet to make. */
export const podsOf = (group: ReplicaSetPods) =>
  group.ready + group.unready + group.missing;

/** Says the pods not made yet apart from the pods not ready, as the bar's outlined segments do. */
export const readyText = (group: ReplicaSetPods) =>
  `${String(group.ready)} of ${String(podsOf(group))} ready${
    group.missing === 0 ? "" : `, ${String(group.missing)} not made yet`
  }`;

export const revisionText = (group: ReplicaSetPods) =>
  group.revision === null ? "" : `revision ${String(group.revision)}`;
