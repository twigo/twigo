import { cn } from "../lib/cn";
import { Tick } from "./tick";

/** A checkbox that looks as `Tick`, in a label that names it; null is neither on nor off. */
export function Checkbox({
  checked,
  onChange,
  describedBy,
  className,
}: {
  checked: boolean | null;
  onChange: (on: boolean) => void;
  /** The id of what is said of it, such as why it cannot be so. */
  describedBy?: string | undefined;
  className?: string;
}) {
  return (
    <span className={cn("relative flex-none", className)}>
      <input
        type="checkbox"
        checked={checked === true}
        ref={(box) => {
          if (box) box.indeterminate = checked === null;
        }}
        aria-describedby={describedBy}
        onChange={(event) => {
          onChange(event.target.checked);
        }}
        className="absolute inset-0 cursor-pointer appearance-none rounded-sm outline-none focus-visible:shadow-[var(--focus-ring)]"
      />
      <Tick on={checked} />
    </span>
  );
}
