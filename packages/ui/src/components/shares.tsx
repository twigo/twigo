import { cn } from "../lib/cn";
import type { Tone } from "../lib/tone";

/** Past this many things the squares give way to a bar as wide as this many. */
const SQUARES_SHOWN = 12;

const ORDER = ["error", "warn", "ok", "idle"] as const satisfies Tone[];

/** Each stands at 3:1 off a row, its band and the selection, and warn is an outline, so no state rests on hue alone. */
const FILL: Readonly<Record<Tone, string>> = {
  error: "bg-error",
  warn: "shadow-[inset_0_0_0_1.5px_var(--share-warn)]",
  ok: "bg-share-ok",
  idle: "bg-quiet/80",
};

/**
 * Counts of things by tone: a square for each, or past `SQUARES_SHOWN` one bar
 * shared out between the tones. A picture of figures that the words beside it
 * say, so a screen reader skips it.
 */
export function Shares({
  counts,
  className,
}: {
  counts: Readonly<Partial<Record<Tone, number>>>;
  className?: string;
}) {
  const kept = ORDER.flatMap((tone) => {
    const count = counts[tone] ?? 0;
    return count > 0 ? [{ tone, count }] : [];
  });
  const total = kept.reduce((sum, { count }) => sum + count, 0);
  if (total === 0) return null;
  const each = total <= SQUARES_SHOWN;
  return (
    <span
      aria-hidden
      className={cn("flex shrink-0 gap-0.5", !each && "w-[142px]", className)}
    >
      {kept.map(({ tone, count }) =>
        each ? (
          Array.from({ length: count }, (_, at) => (
            <span
              key={`${tone}/${String(at)}`}
              data-fill={tone}
              className={cn("size-2.5 shrink-0 rounded-xs", FILL[tone])}
            />
          ))
        ) : (
          <span
            key={tone}
            data-fill={tone}
            className={cn("h-2.5 min-w-1.5 basis-0 rounded-xs", FILL[tone])}
            style={{ flexGrow: count }}
          />
        ),
      )}
    </span>
  );
}
