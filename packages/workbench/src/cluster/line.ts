import { createContext, useContext, useId, useLayoutEffect } from "react";

interface Line {
  /** Whether a line over the view says what keeps its cluster from being read. */
  readonly says: boolean;
  /** A view under the line tells whether it has read anything, and with `undefined` that it says no more. */
  readonly read: (view: string, read: boolean | undefined) => void;
}

export const LineContext = createContext<Line | undefined>(undefined);

/**
 * Whether the line over the view says why its cluster is not read, so that the
 * view does not repeat it. A view that gives `read` tells the line whether it
 * holds anything of the cluster. Outside a `ClusterLine` there is none.
 */
export function useClusterLine(read?: boolean): boolean {
  const line = useContext(LineContext);
  const view = useId();
  const tell = line?.read;
  useLayoutEffect(() => {
    if (read === undefined) return;
    tell?.(view, read);
    return () => tell?.(view, undefined);
  }, [tell, view, read]);
  return line?.says ?? false;
}
