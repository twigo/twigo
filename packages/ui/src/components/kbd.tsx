import { cn } from "../lib/cn";

// A keycap chip for shortcut hints. Pair with fmtBinding() so the glyphs match
// the platform; this just standardizes how a shortcut looks everywhere.
export function Kbd({
  children,
  className,
  "aria-hidden": hidden,
}: {
  children: React.ReactNode;
  className?: string;
  /** For a key a control shows beside its name: a shortcut, which the control's `aria-keyshortcuts` says, not part of its name. */
  "aria-hidden"?: boolean;
}) {
  return (
    <kbd
      aria-hidden={hidden}
      className={cn(
        "inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-sm bg-keycap px-1 font-sans text-2xs leading-none text-support",
        className,
      )}
    >
      {children}
    </kbd>
  );
}
