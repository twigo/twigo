import type { ContextAccess, ContextColor } from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { accessOfSpace, chipLabel, chipLead } from "../spaces/modes";

/** What the chip says of the active context, and of its cluster's trouble in the mode's place while there is some. */
export interface ChipWords {
  readonly access: ContextAccess;
  readonly context: string;
  readonly color: ContextColor;
  readonly label: string;
  readonly trouble: Trouble | undefined;
}

export interface Trouble {
  readonly tone: Tone;
  /** `reconnecting` */
  readonly words: string;
  readonly why: string;
}

export function useChip(): ChipWords | undefined {
  const { spaces, catalog, colors, spaceStatus } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(catalog.changes);
  useChanges(colors.changes);
  useChanges(spaceStatus.changes);
  const space = spaces.active;
  const access = space && accessOfSpace(catalog, space);
  const [context] = space?.contexts ?? [];
  if (!access || context === undefined) return undefined;
  const color = colors.of(context);
  const status = spaceStatus.get(space.id);
  return status?.trouble === undefined
    ? { access, context, color, label: chipLabel(access), trouble: undefined }
    : {
        access,
        context,
        color,
        label: chipLead(access),
        trouble: {
          tone: status.tone,
          words: status.trouble,
          why: status.label,
        },
      };
}

export const saidOf = ({ label, trouble }: ChipWords) =>
  trouble ? `${label} · ${trouble.words}` : label;

/** Whether the mode is one to notice: a production context, an unlock that runs out, or a cluster that is not reached. */
export const isNotable = ({ access, trouble }: ChipWords) =>
  trouble !== undefined ||
  access.unlockedUntil !== null ||
  access.environment === "production";

/** What the chip shows, for a part that measures it: it is as wide as before while this is the same. */
export function useChipShown(): string {
  const chip = useChip();
  if (!chip) return "";
  const { mode, unlockedUntil } = chip.access;
  return JSON.stringify([
    isNotable(chip),
    mode,
    unlockedUntil !== null,
    saidOf(chip),
  ]);
}
