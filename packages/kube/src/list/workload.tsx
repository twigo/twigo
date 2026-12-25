import type { Resource, Row, Workload } from "@twigo/protocol";
import { PODS } from "../kinds";
import { KindIcon } from "../KindIcon";
import { ObjectName } from "../ObjectName";
import { refResource } from "../object/useObject";

/** A workload's name after the icon of what it is; static pods of several nodes are pods. */
export function WorkloadName({
  workload: { row, object },
  at,
  resources,
}: {
  workload: Workload;
  at: number;
  resources: readonly Resource[];
}) {
  const gvr = object
    ? (refResource(resources, object)?.gvr ?? {
        group: object.group,
        version: object.version,
        resource: "",
      })
    : PODS;
  return (
    <span className="flex min-w-0 items-center gap-1.5 font-semibold">
      <span
        role="img"
        aria-label={object?.kind ?? "Pod"}
        className="flex shrink-0"
      >
        <KindIcon gvr={gvr} className="size-3.5 text-support" />
      </span>{" "}
      <ObjectName name={String(row.cells[at])} generated={row.generated} />
    </span>
  );
}

/** A pod's name under its workload: what tells it from its siblings, which is what was generated of it. */
export function SiblingName({ row, at }: { row: Row; at: number }) {
  const name = String(row.cells[at]);
  return row.generated === null ? (
    <ObjectName name={name} generated={null} />
  ) : (
    <ObjectName name={name.slice(row.generated)} generated={0} />
  );
}
