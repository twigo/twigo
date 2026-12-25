import { useEffect, useId } from "react";
import { refusal, type Gvr, type Parts, type ViewState } from "@twigo/protocol";
import { Changes, isClusterFailure, type ErrorLike } from "@twigo/workbench";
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

/**
 * What the views that read each cluster say is wrong with its connection,
 * which its card says once for them all (ARCHITECTURE 4.2). A view that is
 * closed, or hears no more of the cluster while it does not show, says
 * nothing.
 */
export class Connections {
  readonly changes = new Changes();
  readonly #lost = new Map<
    string | object,
    { readonly space: string; readonly lost: Lost }
  >();

  say(view: string | object, space: string, lost: Lost | undefined): void {
    const said = lost && { space, lost };
    if (JSON.stringify(this.#lost.get(view)) === JSON.stringify(said)) return;
    if (said) this.#lost.set(view, said);
    else this.#lost.delete(view);
    this.changes.emit();
  }

  lost(space: string): Lost | undefined {
    return saysWhy(
      [...this.#lost.values()].flatMap((said) =>
        said.space === space ? [said.lost] : [],
      ),
    );
  }
}

/** Says what the caller's view lost for as long as it is mounted. */
export function useLost(
  connections: Connections,
  space: string,
  lost: Lost | undefined,
): void {
  const view = useId();
  useEffect(() => {
    connections.say(view, space, lost);
  });
  useEffect(
    () => () => {
      connections.say(view, space, undefined);
    },
    [connections, view, space],
  );
}
