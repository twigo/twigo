import type { ObjectRef, Replicas } from "@twigo/protocol";
import { SegmentBar, TonedText, type BarRun } from "@twigo/ui";
import { desiredText, readyText, revisionText, wantedPods } from "./replicas";
import { TONE } from "./tone";
import { ValueView } from "./values";

/**
 * A Deployment's desired pods as a bar of one segment for each, grouped by
 * the ReplicaSet that runs them, the newest revision last, and a line for
 * each ReplicaSet, the newest first. The lines say each ReplicaSet's pods
 * ready, not ready and not made yet, so the bar is hidden from a screen
 * reader; the tone of the pods not ready is the line's colour only.
 */
export function ReplicasView({
  replicas,
  onOpen,
}: {
  replicas: Replicas;
  onOpen: (target: ObjectRef) => void;
}) {
  const { desired, groups } = replicas;
  const wanted = wantedPods(groups);
  const bar: BarRun[][] = [
    ...groups.map((group): BarRun[] => [
      { count: group.ready, tone: "ok" },
      { count: group.unready, tone: TONE[group.tone] },
      { count: group.missing },
    ]),
    [{ count: Math.max(0, desired - wanted) }],
  ];
  const note = desiredText(replicas);
  return (
    <div className="flex flex-col gap-2">
      <SegmentBar groups={bar} />
      <ul className="flex flex-col gap-1">
        {[...groups].reverse().map((group) => (
          <li
            key={group.replicaSet.name}
            className="flex flex-wrap items-baseline gap-x-3"
          >
            <span className="text-label text-support">
              {revisionText(group)}
            </span>{" "}
            <ValueView
              value={{
                type: "link",
                target: group.replicaSet,
                text: group.replicaSet.name,
              }}
              onOpen={onOpen}
              compact
            />{" "}
            <TonedText tone={TONE[group.tone]} className="tabular-nums">
              {readyText(group)}
            </TonedText>
          </li>
        ))}
      </ul>
      {note !== undefined && (
        <p className="text-label text-support tabular-nums">{note}</p>
      )}
    </div>
  );
}
