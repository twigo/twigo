import type { Tree } from "@twigo/protocol";
import { isClusterFailure } from "@twigo/workbench";

/**
 * Which kinds of a tree say why they are not read, and whether some are still
 * to come: why the cluster is not read is the line's to say, where `lined` says
 * there is one over the view.
 */
export function readOf({ listed, unavailable }: Tree, lined: boolean) {
  const told = unavailable.filter(
    ({ error }) => !(lined && isClusterFailure(error.code)),
  );
  return { told, unread: !listed || told.length < unavailable.length };
}
