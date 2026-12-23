import { Lock, ShieldAlert } from "lucide-react";
import type { ContextColor, Environment, Mode } from "@twigo/protocol";
import { cn } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { contextInk } from "../spaces/colors";
import { environmentLabel, modeLabel, NOT_MARKED } from "../spaces/modes";
import { spaceMark } from "../parts/spaceMark";

const TINT: Readonly<Record<ContextColor, string>> = {
  red: "bg-context-red/14",
  orange: "bg-context-orange/14",
  yellow: "bg-context-yellow/14",
  green: "bg-context-green/14",
  blue: "bg-context-blue/14",
  purple: "bg-context-purple/14",
};

/**
 * Where a dialog acts: the tile of the context's space, which stays on the
 * dialog whichever space is shown, then the context's type or mode, or that
 * nobody marked it, and its name.
 */
export function ContextBadge({
  context,
  environment,
  mode,
  unmarked = false,
}: {
  context: string;
  environment: Environment | null;
  mode: Mode;
  unmarked?: boolean;
}) {
  const { colors, spaces } = useWorkbench();
  useChanges(colors.changes);
  useChanges(spaces.changes);
  const color = colors.of(context);
  const space = spaces.ofContext(context);
  const type = environment === null ? undefined : environmentLabel(environment);
  const label = unmarked
    ? NOT_MARKED
    : (type ?? (mode === "read-write" ? undefined : modeLabel(mode)));
  const Icon = mode === "guarded" ? ShieldAlert : Lock;
  return (
    <>
      {spaceMark(space)}
      {label && (
        <span
          className={cn(
            "flex h-5 items-center gap-1 rounded-sm px-[7px] text-2xs font-semibold",
            TINT[color],
          )}
          style={{ color: contextInk(color) }}
        >
          {mode !== "read-write" && <Icon aria-hidden className="size-3" />}
          {label}
        </span>
      )}
      <span className="text-support">{context}</span>
    </>
  );
}
