import { wire } from "./error";
import type { IpcError as Wire, ViewState } from "./generated";

const CLASSES: Record<
  ViewState["state"],
  { shows: boolean; refused: boolean; rank: number }
> = {
  ready: { shows: true, refused: false, rank: 0 },
  stale: { shows: true, refused: false, rank: 1 },
  relisting: { shows: true, refused: false, rank: 2 },
  syncing: { shows: false, refused: false, rank: 3 },
  connecting: { shows: false, refused: false, rank: 4 },
  queued: { shows: false, refused: false, rank: 5 },
  forbidden: { shows: false, refused: true, rank: 6 },
  unauthorized: { shows: false, refused: true, rank: 7 },
  error: { shows: false, refused: true, rank: 8 },
};

export function showsRows({ state }: ViewState): boolean {
  return CLASSES[state].shows;
}

/** Whether a part or a view stays down until the person or the server acts. */
export function isRefused({ state }: ViewState): boolean {
  return CLASSES[state].refused;
}

export function readiness(state: ViewState): number {
  return CLASSES[state.state].rank;
}

/** The least ready of some states, as Rust's `combine` has it: syncing ones add up. */
export function leastReady(states: Iterable<ViewState>): ViewState {
  let worst: ViewState = { state: "ready" };
  let loaded = 0;
  for (const state of states) {
    if (state.state === "syncing") loaded += state.loaded;
    if (readiness(state) > readiness(worst)) worst = state;
  }
  return worst.state === "syncing" ? { state: "syncing", loaded } : worst;
}

type Refused = Extract<
  ViewState,
  { state: "forbidden" | "unauthorized" | "error" }
>;

/**
 * What the cluster's refusal says as an error, in the words of Rust's
 * `ViewState::refusal`: none for a state that is not one.
 */
export function refusal(state: Refused): Wire;
export function refusal(state: ViewState): Wire | undefined;
export function refusal(state: ViewState): Wire | undefined {
  switch (state.state) {
    case "forbidden":
      return wire(
        "server.forbidden",
        `You may not ${state.verb} ${state.resource}.`,
      );
    case "unauthorized":
      return wire(
        "server.unauthorized",
        "The cluster does not accept the credentials.",
      );
    case "error":
      return state.error;
    case "queued":
    case "connecting":
    case "syncing":
    case "ready":
    case "relisting":
    case "stale":
      return undefined;
  }
}
