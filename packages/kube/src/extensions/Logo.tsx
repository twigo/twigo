import { Blocks } from "lucide-react";
import { cn } from "@twigo/ui";

/**
 * A logo's source. Only ever that of an image, where nothing in the SVG runs
 * or loads.
 */
const picture = (icon: string) =>
  `data:image/svg+xml,${encodeURIComponent(icon)}`;

const PLATE = {
  sm: "size-9",
  md: "size-11",
  lg: "size-14",
  xl: "size-[72px]",
} as const;

/**
 * An extension's picture on the paper it was drawn for, the same for every
 * shape of logo.
 */
export function Logo({
  icon,
  size,
}: {
  icon: string | null;
  size: keyof typeof PLATE;
}) {
  return (
    <span
      className={cn(
        "flex shrink-0 items-center justify-center",
        icon !== null &&
          "rounded-lg bg-logo-plate shadow-[0_0_0_1px_var(--border),var(--shadow-sm)]",
        PLATE[size],
      )}
    >
      {icon === null ? (
        <Blocks aria-hidden className="size-1/2 text-support" />
      ) : (
        <img alt="" src={picture(icon)} className="size-[68%] object-contain" />
      )}
    </span>
  );
}

/** Light in the colours of an extension's picture, behind what stands over it. */
export function Glow({
  icon,
  className,
}: {
  icon: string | null;
  className: string;
}) {
  return (
    icon !== null && (
      <img
        alt=""
        aria-hidden
        src={picture(icon)}
        className={cn(
          "pointer-events-none absolute -z-10 object-contain blur-3xl saturate-[2.5]",
          className,
        )}
      />
    )
  );
}
