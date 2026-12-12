import type { ReactNode } from "react";
import { cn } from "../lib/cn";

/** Text that opens something: a link to another object, in the content role, underlined in the quiet one. */
export function LinkButton({
  onClick,
  title,
  label,
  className,
  children,
}: {
  onClick: () => void;
  title?: string;
  /** Its accessible name, where its text shows only a part of what the link names; the words it shows come in it, in order. */
  label?: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={label}
      onClick={onClick}
      className={cn(
        "rounded-sm text-left text-content underline decoration-quiet decoration-1 underline-offset-3 outline-none hover:decoration-content focus-visible:decoration-content focus-visible:shadow-[var(--focus-ring)]",
        className,
      )}
    >
      {children}
    </button>
  );
}
