import { Check, Minus } from "lucide-react";

/** A box ticked or not, as a list's mark shows it; null where some of what it stands for is. */
export function Tick({ on }: { on: boolean | null }) {
  const Mark = on === null ? Minus : Check;
  return (
    <span
      aria-hidden
      className={
        on === false
          ? "block size-3.5 rounded-sm shadow-[inset_0_0_0_1px_var(--input)]"
          : "flex size-3.5 items-center justify-center rounded-sm bg-brand-fill text-brand-foreground"
      }
    >
      {on !== false && <Mark className="size-3" />}
    </span>
  );
}
