import type { Resource } from "@twigo/protocol";
import { canShell } from "../exec/kinds";
import { canForward } from "../forward/kinds";
import { logsKind } from "../logs/entries";

/** The context keys of what a list's selected or hovered row is: the list's resource, or a workload's. */
export function kindKeys({ gvr, kind, namespaced, subresources }: Resource) {
  return {
    "resource.logs": logsKind(gvr) !== undefined,
    "resource.shell": canShell(gvr),
    "resource.forward": canForward(gvr),
    "resource.group": gvr.group,
    "resource.kind": kind,
    "resource.namespaced": namespaced,
    "resource.scalable": subresources.includes("scale"),
    "resource.statusServed": subresources.includes("status"),
  };
}
