import { createContext, useContext, useId, useLayoutEffect } from "react";

/** What a view holds of its cluster: nothing, only what it read before, or what still comes. */
export type Holds = "nothing" | "kept" | "live";

/** What several parts hold between them: what still comes, if any of theirs does, else what any of them read. */
export function heldBetween(parts: readonly Holds[]): Holds {
  if (parts.includes("live")) return "live";
  return parts.includes("kept") ? "kept" : "nothing";
}

/** What is said of a cluster is made of facts that come tens of milliseconds apart, and would blink. */
const SETTLES_MS = 200;
/** A try of other credentials takes the refusal of those before back until the cluster answers, some round trips later. */
const ANSWERS_MS = 2_000;

/**
 * How long what is said of a cluster goes on after there is something else to
 * say, or nothing: where a refusal was said and nothing was read since
 * (`refused`), until the cluster has had time to answer the next credentials.
 */
export const settlesIn = (says: boolean, refused: boolean): number =>
  !says && refused ? ANSWERS_MS : SETTLES_MS;

interface Line {
  /** Whether a line over the view says what keeps its cluster from being read. */
  readonly says: boolean;
  /** A view under the line tells what it holds, and with `undefined` that it says no more. */
  readonly tell: (view: string, holds: Holds | undefined) => void;
}

export const LineContext = createContext<Line | undefined>(undefined);

/**
 * Whether the line over the view says why its cluster is not read, so that the
 * view does not repeat it. A view that gives `holds` tells the line what it
 * holds of the cluster. Outside a `ClusterLine` there is none.
 */
export function useClusterLine(holds?: Holds): boolean {
  const line = useContext(LineContext);
  const view = useId();
  const tell = line?.tell;
  useLayoutEffect(() => {
    if (holds === undefined) return;
    tell?.(view, holds);
    return () => tell?.(view, undefined);
  }, [tell, view, holds]);
  return line?.says ?? false;
}
