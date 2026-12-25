import { useChanges, useWorkbench } from "../react";

/**
 * Tells a screen reader what the window says at its edges, wherever the
 * person is: why the active cluster is not read, as the line over its view
 * says it, else how it is reached, which its card says in the mode's place
 * while it is not, and each thing that comes to wait for the person
 * (ARCHITECTURE 4.1). The region stays as its words come and go.
 */
export function Announcer() {
  const { spaces, spaceStatus, waits } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(spaceStatus.changes);
  useChanges(waits.changes);
  const space = spaces.active;
  const state = space && spaceStatus.get(space.id);
  // A cluster that has yet to answer says nothing until that takes long, as on its card.
  const reached =
    spaceStatus.line ??
    state?.trouble ??
    (state?.tone === "ok" ? state.label : undefined);
  return (
    <div role="status" aria-atomic={false} className="sr-only">
      {space && reached && <p>{`${space.name}: ${reached}`}</p>}
      {waits.list.map(({ id, text }) => (
        <p key={id}>{text}</p>
      ))}
    </div>
  );
}
