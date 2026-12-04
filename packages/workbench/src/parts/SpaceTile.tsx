import type { ReactNode } from "react";
import type { Space } from "@twigo/protocol";
import { Tile } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { initials } from "./spaceBadge";

/**
 * A space's tile (ARCHITECTURE 4.2): two letters on the tint of its
 * context's colour, as the rail and the cluster's home show it.
 */
export function SpaceTile({
  space,
  size,
  label,
  className,
  children,
}: {
  space: Space;
  size?: "sm" | "md";
  /** The name the tile stands for, where nothing beside it says it. */
  label?: string;
  className?: string;
  /** Drawn over the tile, such as the rail's connection dot. */
  children?: ReactNode;
}) {
  const { colors } = useWorkbench();
  useChanges(colors.changes);
  return (
    <Tile
      letters={initials(space.name)}
      color={colors.ofSpace(space)}
      {...(label !== undefined && { label })}
      {...(size && { size })}
      className={className}
    >
      {children}
    </Tile>
  );
}
