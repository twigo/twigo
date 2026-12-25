import type { ReactNode } from "react";

/** A share under this draws nothing. */
const LEAST = 0.04;

/**
 * A figure at the end of its cell, and before it a track with its share of
 * `max`, the largest figure it is compared with. The track is a picture of the
 * figures, so a screen reader skips it.
 */
export function Measure({
  value,
  max,
  children,
}: {
  value: number | undefined;
  max: number;
  children: ReactNode;
}) {
  const share = value === undefined || max <= 0 ? 0 : Math.min(value / max, 1);
  return (
    <span className="flex items-center justify-end gap-2">
      <span aria-hidden className="flex h-1 w-9 shrink-0">
        {share >= LEAST && (
          <span
            className="rounded-full bg-content/35"
            style={{ width: `${String(share * 100)}%` }}
          />
        )}
      </span>
      <span className="min-w-11 text-right">{children}</span>
    </span>
  );
}
