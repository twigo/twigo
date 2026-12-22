import type { Space } from "@twigo/protocol";
import { Tile } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { initials } from "./spaceBadge";

/**
 * A space's tile (ARCHITECTURE 4.2): two letters on the tint of its
 * context's colour, as the cluster's home shows it.
 */
export function SpaceTile({
  space,
  size,
  className,
}: {
  space: Space;
  size?: "sm" | "md";
  className?: string;
}) {
  const { colors } = useWorkbench();
  useChanges(colors.changes);
  return (
    <Tile
      letters={initials(space.name)}
      color={colors.ofSpace(space)}
      {...(size && { size })}
      className={className}
    />
  );
}
