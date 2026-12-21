import type { Blocked, Forward } from "@twigo/protocol";
import {
  canUnlock,
  type ContextKeyDescriptor,
  type ContextKeys,
  type Lookup,
} from "@twigo/workbench";
import { listensOn, webOf } from "./words";

/**
 * Whether a start may get past what a forward failed on: the clients it
 * builds reach the cluster the context names now and meet that one's mode,
 * and an unlock lifts any lock it reaches.
 */
function startMayPass(blocked: Blocked): boolean {
  return blocked.source.kind === "moved" || canUnlock(blocked);
}

export const FORWARD_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "forwardsFocus",
    description: "The focus is in the Port forwards page.",
  },
  {
    key: "forwards.page",
    description: "The actions are the Port forwards page's.",
    internal: true,
  },
  {
    key: "forwards.runningCount",
    description: "How many forwards of the active cluster are running.",
  },
  {
    key: "forward.id",
    description: "The id of the forward a row or tab is.",
    internal: true,
  },
  { key: "forward.selected", description: "The row or tab is a forward." },
  { key: "forward.running", description: "That forward is not stopped." },
  { key: "forward.startable", description: "That forward can start again." },
  {
    key: "forward.movable",
    description: "That forward can move to another local port.",
  },
  {
    key: "forward.web",
    description: "That forward serves a page that opens in a browser.",
  },
];

/**
 * What a forward's commands read: which one it is, and what its state lets be
 * done to it. A forward that failed on a lock no start may get past may
 * neither start nor move until the lock goes.
 */
export function forwardKeys(
  forward: Forward,
): Readonly<Record<string, boolean | number>> {
  const { state } = forward;
  const locked =
    state.state === "failed" &&
    state.error.blocked !== undefined &&
    !startMayPass(state.error.blocked);
  const listens = listensOn(forward).length > 0;
  return {
    "forward.id": forward.id,
    "forward.selected": true,
    "forward.running": state.state !== "stopped",
    "forward.startable":
      !locked &&
      (state.state === "stopped" ||
        state.state === "failed" ||
        state.state === "reconnecting"),
    "forward.movable": !locked,
    "forward.web":
      webOf(forward) !== undefined && listens && state.state !== "failed",
  };
}

/** `lookup`, answering the forward's keys as well. */
export function withForward(keys: ContextKeys, forward: Forward): Lookup {
  return keys.overlay(keys.lookup(null), forwardKeys(forward));
}
