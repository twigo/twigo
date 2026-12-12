import type { ReplicaSetPods, Replicas } from "@twigo/protocol";

/** The pods a ReplicaSet runs or wants: the ones it has ready, the ones it has not, and the ones it has yet to make. */
export const podsOf = (group: ReplicaSetPods) =>
  group.ready + group.unready + group.missing;

export const wantedPods = (groups: readonly ReplicaSetPods[]) =>
  groups.reduce((sum, group) => sum + podsOf(group), 0);

/** How many pods a Deployment wants, said only where its ReplicaSets' pods add up to another number or it wants none. */
export const desiredText = ({ desired, groups }: Replicas) =>
  desired === 0 || wantedPods(groups) !== desired
    ? `${String(desired)} desired`
    : undefined;

/** Says the pods not made yet apart from the pods not ready, as the bar's outlined segments do, and which of those fail. */
export const readyText = (group: ReplicaSetPods) =>
  `${String(group.ready)} of ${String(podsOf(group))} ready${
    group.missing === 0 ? "" : `, ${String(group.missing)} not made yet`
  }${group.crashing === 0 ? "" : ` · ${String(group.crashing)} crashing`}`;

export const revisionText = (group: ReplicaSetPods) =>
  group.revision === null ? "" : `revision ${String(group.revision)}`;
