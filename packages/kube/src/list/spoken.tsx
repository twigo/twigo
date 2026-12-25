import type { Resource } from "@twigo/protocol";
import { ObjectName } from "../ObjectName";
import { spokenOf } from "./spokenOf";
import { KindMark } from "./workload";

export function SpokenName({
  resources,
  printed,
}: {
  resources: readonly Resource[];
  printed: string;
}) {
  const spoken = spokenOf(resources, printed);
  if (!spoken) return <span className="text-support">{printed}</span>;
  const { resource, kind, name } = spoken;
  return (
    <span className="flex min-w-0 items-center gap-1.5">
      <KindMark
        gvr={resource?.gvr ?? { group: "", version: "", resource: "" }}
        kind={resource?.kind ?? kind}
      />{" "}
      <ObjectName name={name} generated={null} />
    </span>
  );
}
