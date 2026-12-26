import { useChanges, useWorkbench } from "../react";
import { SessionsButton } from "./SessionsButton";
import { useHiddenSessions } from "./useHiddenSessions";
import { WaitsButton } from "./WaitsButton";

/**
 * The foot of the side bar (ARCHITECTURE 4.1), there only while it has
 * something to say: the sessions of a hidden panel, and what waits for the
 * person. The places give up the room, and no row of them moves.
 */
export function SideFoot() {
  const { waits } = useWorkbench();
  useChanges(waits.changes);
  const sessions = useHiddenSessions();
  if (sessions === 0 && waits.list.length === 0) return null;
  return (
    <div className="flex shrink-0 flex-col border-t border-border-subtle py-1.5">
      <SessionsButton inFoot />
      <WaitsButton look="row" />
    </div>
  );
}
