import type { ReplicaSetPods } from "@twigo/protocol";

/** The pods a ReplicaSet runs or wants: the ones it has ready, the ones it has not, and the ones it has yet to make. */
export const podsOf = (group: ReplicaSetPods) =>
  group.ready + group.unready + group.missing;

export const readyText = (group: ReplicaSetPods) =>
  `${String(group.ready)} of ${String(podsOf(group))} ready`;

export const revisionText = (group: ReplicaSetPods) =>
  group.revision === null ? "" : `revision ${String(group.revision)}`;
