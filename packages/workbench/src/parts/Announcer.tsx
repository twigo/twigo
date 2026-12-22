import { useChanges, useWorkbench } from "../react";

/**
 * Tells a screen reader what the window says at its edges, wherever the
 * person is: how the active cluster is reached, which its card says in the
 * mode's place while it is not, and each thing that comes to wait for the
 * person (ARCHITECTURE 4.1). The region stays as its words come and go.
 */
export function Announcer() {
  const { spaces, spaceStatus, waits } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(spaceStatus.changes);
  useChanges(waits.changes);
  const space = spaces.active;
  const state = space && spaceStatus.get(space.id);
  return (
    <div role="status" aria-atomic={false} className="sr-only">
      {state && <p>{`${space.name}: ${state.trouble ?? state.label}`}</p>}
      {waits.list.map(({ id, text }) => (
        <p key={id}>{text}</p>
      ))}
    </div>
  );
}
