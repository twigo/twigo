import type { Gvr } from "@twigo/protocol";
import { isPods } from "../kinds";

/** Whether a resource has shells: a pod's (ARCHITECTURE 4.4). */
export function canShell(gvr: Gvr): boolean {
  return isPods(gvr);
}
