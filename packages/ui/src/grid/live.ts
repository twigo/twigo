import { createContext, useContext } from "react";
import type { Action, ActionGroups } from "../components/actions";

/**
 * What a row's actions read from the grid when they show. It changes with
 * every render of the grid, as the owner's menu and handlers do, and draws
 * again only the actions mounted, never a row.
 */
export interface GridLive {
  readonly menu: ActionGroups;
  readonly inline: ((data: unknown) => readonly Action[]) | undefined;
  readonly onRest: ((data: unknown) => () => void) | undefined;
  /** What the columns at the row's end that may be covered take. */
  readonly room: number;
  readonly select: (id: string, data: unknown) => void;
}

export const Live = createContext<GridLive | undefined>(undefined);

export function useLive(): GridLive {
  const live = useContext(Live);
  if (!live) throw new Error("a row's actions need the grid that draws them");
  return live;
}
