import type { Gvr, Resource, Row, Workload } from "@twigo/protocol";
import { cn } from "@twigo/ui";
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
    <KindName
      gvr={gvr}
      kind={object?.kind ?? "Pod"}
      row={row}
      name={String(row.cells[at])}
    />
  );
}

/** A name after the icon of what it names. */
export function KindName({
  gvr,
  kind,
  row: { generated },
  name,
  strong = true,
}: {
  gvr: Gvr;
  kind?: string | undefined;
  row: Row;
  name: string;
  strong?: boolean;
}) {
  return (
    <span
      className={cn(
        "flex min-w-0 items-center gap-1.5",
        strong && "font-semibold",
      )}
    >
      <KindMark gvr={gvr} kind={kind} />
      {kind !== undefined && " "}
      <ObjectName name={name} generated={generated} />
    </span>
  );
}

/** A kind's icon, which says `kind` where the list holds more kinds than one. */
export function KindMark({
  gvr,
  kind,
}: {
  gvr: Gvr;
  kind?: string | undefined;
}) {
  return (
    <span
      {...(kind === undefined
        ? { "aria-hidden": true }
        : { role: "img", "aria-label": kind })}
      className="flex shrink-0"
    >
      <KindIcon gvr={gvr} className="size-3.5 text-support" />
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
