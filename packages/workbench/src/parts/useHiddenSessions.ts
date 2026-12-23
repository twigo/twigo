import { useChanges, useWorkbench } from "../react";

/** How many sessions of the active cluster run on in its hidden panel. */
export function useHiddenSessions(): number {
  const { editors, spaces } = useWorkbench();
  useChanges(editors.changes);
  useChanges(editors.sessionChanges);
  useChanges(spaces.changes);
  const space = spaces.active;
  return space && !spaces.state(space.id).panel.visible
    ? editors.sessionsIn(space.id)
    : 0;
}
