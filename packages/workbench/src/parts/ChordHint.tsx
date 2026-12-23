import { Kbd } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";

/** The keys pressed of a chord, while it waits for the next: where quick access drops, so that nothing moves for it. */
export function ChordHint() {
  const { keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const { pending } = keybindings;
  if (pending.length === 0) return null;
  return (
    <div
      role="status"
      className="pointer-events-none absolute top-10 left-1/2 z-50 flex h-8 -translate-x-1/2 items-center gap-1.5 rounded-lg border border-border bg-popover/90 px-2.5 text-xs whitespace-nowrap text-support shadow-lg backdrop-blur-xl"
    >
      <Kbd>{keybindings.label(pending)}</Kbd> then the next key…
    </div>
  );
}
