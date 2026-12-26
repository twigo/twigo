import { useEffect, useId } from "react";
import {
  refusal,
  showsRows,
  type Gvr,
  type Parts,
  type ViewState,
} from "@twigo/protocol";
import {
  Changes,
  isClusterFailure,
  type ErrorLike,
  type Holds,
} from "@twigo/workbench";
import { isServersOwn } from "./kinds";
import { familyOf } from "./list/errorWords";

/**
 * What is wrong with the connection to a cluster, as a view of it says: a
 * stream that is tried again while what it read stays, with why once a try
 * has failed, or what keeps the view from reading at all.
 */
export type Lost =
  | { readonly retried: true; readonly error?: ErrorLike }
  | { readonly retried: false; readonly error: ErrorLike };

/**
 * What the state of a view of `gvr` says is wrong with the connection: a
 * stream that broke off, or credentials the cluster does not take. An answer
 * of the server, a `503` that may pass or a `401`, is the cluster's only where
 * the API server itself serves the kind, since another API can be down, or
 * refuse, alone. Only what is tried again and may pass is a reconnection:
 * rows that stay over refused credentials wait for others.
 */
export function lostBy(state: ViewState, gvr: Gvr): Lost | undefined {
  const every = ({ code }: ErrorLike) =>
    code !== "server.unauthorized" && isClusterFailure(code);
  const passes = ({ code }: ErrorLike) =>
    code !== "server.unauthorized" &&
    (familyOf(code) === "connect" || familyOf(code) === "server");
  switch (state.state) {
    case "stale":
    case "connecting": {
      const { cause } = state;
      if (!cause)
        return state.state === "stale" ? { retried: true } : undefined;
      return isServersOwn(gvr) || every(cause)
        ? { error: cause, retried: passes(cause) }
        : undefined;
    }
    case "error":
      return every(state.error)
        ? { error: state.error, retried: false }
        : undefined;
    case "unauthorized":
      return isServersOwn(gvr)
        ? { error: refusal(state), retried: false }
        : undefined;
    case "queued":
    case "syncing":
    case "ready":
    case "relisting":
    case "forbidden":
      return undefined;
  }
}

const saysWhy = (lost: readonly Lost[]): Lost | undefined =>
  lost.find(({ error }) => error !== undefined) ?? lost[0];

/**
 * `lostBy` of a list: its parts' own states tell it, where there are any not
 * ready, as the list's calls one that waits for a stream slot stale too.
 */
export function lostIn(
  { status, parts }: { readonly status: ViewState; readonly parts: Parts },
  gvr: Gvr,
): Lost | undefined {
  const states =
    parts.unready.length > 0
      ? parts.unready.map(({ state }) => state)
      : [status];
  return saysWhy(states.flatMap((state) => lostBy(state, gvr) ?? []));
}

/** What a view in this state holds of its cluster. */
export function heldBy(state: ViewState): Holds {
  if (!showsRows(state)) return "nothing";
  return state.state === "stale" ? "kept" : "live";
}

/** `heldBy` of a list, whose state is its worst part's while the rows of the ready ones still come. */
export function heldIn({
  status,
  parts: { count, unready },
}: {
  readonly status: ViewState;
  readonly parts: Parts;
}): Holds {
  return showsRows(status) && unready.length > 0 && count > unready.length
    ? "live"
    : heldBy(status);
}

/**
 * What the views that read each cluster say is wrong with its connection,
 * which its card says once for them all (ARCHITECTURE 4.2), and whether what
 * they hold still comes. A view that is closed, or hears no more of the
 * cluster while it does not show, says nothing.
 */
export class Connections {
  readonly changes = new Changes();
  readonly #said = new Map<
    string | object,
    {
      readonly space: string;
      readonly lost: Lost | undefined;
      readonly comes: boolean;
    }
  >();

  /** By space, when a view last stopped saying that what it holds still comes, its connection lost. */
  readonly #stopped = new Map<string, number>();

  say(
    view: string | object,
    space: string,
    lost: Lost | undefined,
    comes: boolean,
  ): void {
    const said = lost || comes ? { space, lost, comes } : undefined;
    const before = this.#said.get(view);
    if (JSON.stringify(before) === JSON.stringify(said)) return;
    if (before?.comes && before.space === space && lost && !comes)
      this.#stopped.set(space, Date.now());
    if (said) this.#said.set(view, said);
    else this.#said.delete(view);
    this.changes.emit();
  }

  lost(space: string): Lost | undefined {
    return saysWhy(this.#of(space).flatMap(({ lost }) => lost ?? []));
  }

  /** Whether a view of the space says that what it holds still comes. */
  comes(space: string): boolean {
    return this.#of(space).some(({ comes }) => comes);
  }

  stopped(space: string): number | undefined {
    return this.#stopped.get(space);
  }

  #of(space: string) {
    return [...this.#said.values()].filter((said) => said.space === space);
  }
}

/** Says what the caller's view lost, and whether what it holds still comes, for as long as it is mounted. */
export function useLost(
  connections: Connections,
  space: string,
  lost: Lost | undefined,
  comes: boolean,
): void {
  const view = useId();
  useEffect(() => {
    connections.say(view, space, lost, comes);
  });
  useEffect(
    () => () => {
      connections.say(view, space, undefined, false);
    },
    [connections, view, space],
  );
}
