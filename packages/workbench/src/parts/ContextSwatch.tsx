import type { ContextColor } from "@twigo/protocol";
import { cn } from "@twigo/ui";

const FILL: Readonly<Record<ContextColor, string>> = {
  red: "bg-context-red",
  orange: "bg-context-orange",
  yellow: "bg-context-yellow",
  green: "bg-context-green",
  blue: "bg-context-blue",
  purple: "bg-context-purple",
};

/** A context's colour as a swatch: round in the colour picker, a small square before a cluster's name. */
export function ContextSwatch({
  color,
  className,
}: {
  color: ContextColor | undefined;
  className?: string;
}) {
  return (
    <span
      aria-hidden
      className={cn(
        "inline-block size-3 shrink-0 rounded-full",
        color ? FILL[color] : "bg-quiet",
        className,
      )}
    />
  );
}

/** The square swatch before a cluster's name. */
export const CLUSTER_SWATCH = "size-2.5 rounded-xs";
