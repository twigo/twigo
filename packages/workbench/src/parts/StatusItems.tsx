import { Lock, LockOpen } from "lucide-react";
import { useChanges, useWorkbench } from "../react";
import { accessOfSpace } from "../spaces/modes";
import type { StatusEntry } from "../views/registry";

/** VS Code's hint while a chord waits for its next key. */
export function useChordEntries(): readonly StatusEntry[] {
  const { keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const { pending } = keybindings;
  if (pending.length === 0) return [];
  return [
    {
      id: "chord",
      text: `(${keybindings.label(pending)}) was pressed. Waiting for the next key…`,
    },
  ];
}

/**
 * The active space at the bar's left end as a mark with no name, which the
 * title bar says: its context's colour as the side bar's swatch has it and a
 * lock while its mode holds writes back, where there is either; a click
 * switches spaces. It shows only while the side bar, which says all of it,
 * is hidden.
 */
export function useSpaceEntries(): readonly StatusEntry[] {
  const { spaces, colors, quickAccess, catalog, sideBar } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(colors.changes);
  useChanges(sideBar.changes);
  const space = spaces.active;
  if (!space || sideBar.shown) return [];
  const accent = colors.ofSpace(space);
  const access = accessOfSpace(catalog, space);
  const icon = access?.unlockedUntil
    ? LockOpen
    : access?.mode === "read-only"
      ? Lock
      : undefined;
  if (!accent && !icon) return [];
  return [
    {
      id: "space",
      text: "",
      ...(accent && { accent }),
      ...(icon && { icon }),
      tooltip: "Switch cluster",
      run: () => {
        quickAccess.show("ctx ");
      },
    },
  ];
}
