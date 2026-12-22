import { cn } from "../lib/cn";
import type { Tone } from "../lib/tone";

/** Segments of one fill in a row: a tone, or none for segments that are empty. */
export interface BarRun {
  readonly count: number;
  readonly tone?: Tone;
}

/** Past this many segments a bar stops drawing one for each and gives each run its share of the width. */
export const SEGMENTS_SHOWN = 30;

const FILL: Readonly<Record<Tone, string>> = {
  error: "bg-error",
  warn: "bg-warn",
  ok: "bg-ok",
  idle: "bg-support",
};

const EMPTY = "shadow-[inset_0_0_0_1px_var(--quiet)]";

function Segment({
  tone,
  className,
  grow,
}: {
  tone: Tone | undefined;
  className?: string;
  grow?: number;
}) {
  return (
    <span
      data-fill={tone ?? "empty"}
      className={cn(
        "min-w-0.5 rounded-xs",
        grow === undefined ? "max-w-6 flex-1 basis-0" : "basis-0",
        tone === undefined ? EMPTY : FILL[tone],
        className,
      )}
      style={grow === undefined ? undefined : { flexGrow: grow }}
    />
  );
}

/**
 * Pods, replicas or any other count of things in groups, as a row of
 * segments in the tones of their states, an empty one for what is wanted and
 * not there. Each group is set apart from the next, and up to
 * `SEGMENTS_SHOWN` segments each thing has its own; past that each run takes
 * its share of the width. The bar is never wider than 32 rem. It is a picture
 * of figures that the words beside it say, so a screen reader skips it, and
 * an empty segment is an outline, so no state rests on hue alone.
 */
export function SegmentBar({
  groups,
  className,
}: {
  groups: readonly (readonly BarRun[])[];
  className?: string;
}) {
  const kept = groups
    .map((runs) => runs.filter((run) => run.count > 0))
    .filter((runs) => runs.length > 0);
  const total = kept.flat().reduce((sum, run) => sum + run.count, 0);
  if (total === 0) return null;
  const each = total <= SEGMENTS_SHOWN;
  return (
    <div aria-hidden className={cn("flex h-2 max-w-lg gap-0.5", className)}>
      {kept.map((runs, group) =>
        runs.map(({ count, tone }, run) => {
          const apart = group > 0 && run === 0 ? "ml-1" : undefined;
          return each ? (
            Array.from({ length: count }, (_, at) => (
              <Segment
                key={`${String(group)}/${String(run)}/${String(at)}`}
                tone={tone}
                className={at === 0 ? apart : undefined}
              />
            ))
          ) : (
            <Segment
              key={`${String(group)}/${String(run)}`}
              tone={tone}
              grow={count}
              className={apart}
            />
          );
        }),
      )}
    </div>
  );
}

const SHARE: Readonly<Record<Tone, string>> = { ...FILL, ok: "bg-ok/70" };

/**
 * Shares of a whole as one thin bar, which a screen reader reads by its
 * `label`: each run takes its share of the width, and where nothing is counted
 * a neutral track stands in, so that nothing moves when the counts come.
 */
export function ShareBar({
  runs,
  label,
  className,
}: {
  runs: readonly Required<BarRun>[];
  label: string;
  className?: string;
}) {
  const kept = runs.filter((run) => run.count > 0);
  return (
    <div
      role="img"
      aria-label={label}
      className={cn("flex h-[3px] gap-0.5", className)}
    >
      {kept.length === 0 ? (
        <span className="flex-1 rounded-full bg-row-active" />
      ) : (
        kept.map(({ count, tone }, at) => (
          <span
            key={at}
            data-fill={tone}
            className={cn("min-w-1 basis-0 rounded-full", SHARE[tone])}
            style={{ flexGrow: count }}
          />
        ))
      )}
    </div>
  );
}
