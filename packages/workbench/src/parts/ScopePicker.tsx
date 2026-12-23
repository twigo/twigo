import { ChevronDown, Folder } from "lucide-react";
import {
  cn,
  CutInTheMiddle,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { scopeWords } from "../spaces/scope";
import { useHandOnFocus } from "./useHandOnFocus";

/** A namespace's characters that its cut leaves. */
const FLOOR = 16;

const BUTTON =
  "flex h-6 min-w-0 items-center gap-1 rounded-md px-1.5 whitespace-nowrap";

/**
 * The namespaces of the active space, which it opens the picker of
 * (ARCHITECTURE 4.2): the first by its name and how many more, or `folded` an
 * icon and how many there are. As a `copy` it is only the look of it, to be
 * measured.
 */
export function ScopePicker({
  folded = false,
  copy = false,
  className,
}: {
  folded?: boolean;
  copy?: boolean;
  className?: string;
}) {
  const { spaces, quickAccess } = useWorkbench();
  useChanges(spaces.changes);
  const ref = useHandOnFocus<HTMLButtonElement>();
  const space = spaces.active;
  if (!space) return null;
  const { namespaces } = spaces.state(space.id);
  const { name, more, shown, all, tooltip } = scopeWords(namespaces);
  const count = namespaces.length;
  const face = folded ? (
    <>
      <Folder aria-hidden className="size-3.5 shrink-0 text-support" />
      {count > 0 && (
        <span className="text-label text-support tabular-nums">{count}</span>
      )}
    </>
  ) : (
    <>
      <CutInTheMiddle text={name} floor={FLOOR} separator="-" />
      {more > 0 && (
        <span className="shrink-0 text-label text-support tabular-nums">
          +{more}
        </span>
      )}
      <ChevronDown aria-hidden className="size-3.5 shrink-0 text-support" />
    </>
  );
  const classes = cn(BUTTON, className);
  if (copy) return <span className={classes}>{face}</span>;
  const told = folded || more > 0 || name.length > FLOOR;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          ref={ref}
          type="button"
          aria-label={`Select namespace, ${folded && count > 0 ? `${String(count)}: ${all}` : shown}`}
          onClick={() => {
            quickAccess.show("ns ");
          }}
          className={cn(
            "outline-none hover:bg-row-hover focus-visible:shadow-[var(--focus-ring)]",
            classes,
          )}
        >
          {face}
        </button>
      </TooltipTrigger>
      {told && (
        <TooltipContent className="wrap-anywhere">{tooltip}</TooltipContent>
      )}
    </Tooltip>
  );
}
