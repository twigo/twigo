import type { OwnedObject } from "@twigo/protocol";
import { cn, StatusLabel } from "@twigo/ui";
import { CAPTIONS, HEALTH_TONE } from "../../list/items";

export const TROUBLE_ICON = {
  failing: "text-error",
  pending: "text-warn-foreground",
};

/** An object's state in its list's words, where that list says one. */
export function State({
  health,
  status,
  className,
}: Pick<OwnedObject, "health" | "status"> & { className?: string }) {
  const word = status ?? (health && CAPTIONS[health]);
  if (!word) return null;
  return (
    <span className={cn("flex min-w-0", className)}>
      {health ? (
        <StatusLabel tone={HEALTH_TONE[health]}>{word}</StatusLabel>
      ) : (
        <span className="truncate">{word}</span>
      )}
    </span>
  );
}
