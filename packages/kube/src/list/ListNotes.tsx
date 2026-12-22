import type { ReactNode, Ref } from "react";
import {
  cn,
  StatusDot,
  TonedText,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  type Tone,
} from "@twigo/ui";
import type { ListNote, RowCount } from "./notes";

/**
 * What a list says of itself before its filter, and how many rows it has.
 * `folded`, with no room for words, the notes are the dot of the first, the
 * worst, which has all of them as its name, and the rows are their number. As
 * a `copy` it is only the look, for the strip to measure.
 */
export function ListNotes({
  notes,
  rows,
  folded,
  copy = false,
  ref,
}: {
  notes: readonly ListNote[];
  rows: RowCount | undefined;
  folded: boolean;
  copy?: boolean;
  ref?: Ref<HTMLDivElement>;
}) {
  const [first] = notes;
  const says = (...lines: (string | undefined)[]) =>
    copy ? [] : lines.filter((line) => line !== undefined);
  return (
    <div
      ref={ref}
      className="flex w-max shrink-0 items-center gap-3 px-1 text-xs whitespace-nowrap text-support"
    >
      {folded
        ? first && (
            <Told
              lines={says(
                ...notes.flatMap(({ text, tooltip }) => [text, tooltip]),
              )}
            >
              <span className="flex size-4 items-center justify-center">
                <Dot
                  tone={first.tone ?? "idle"}
                  moves={first.tone !== undefined && !copy}
                  label={notes.map(({ text }) => text).join(", ")}
                />
              </span>
            </Told>
          )
        : notes.map(({ text, tone, tooltip }) => (
            <Told key={text} lines={says(tooltip)}>
              <span className="flex items-center gap-1.5">
                {tone && <Dot tone={tone} moves={!copy} />}
                <TonedText tone={tone ?? "idle"} className="tabular-nums">
                  {text}
                </TonedText>
              </span>
            </Told>
          ))}
      {rows && (
        <Told lines={folded ? says(`${rows.total} ${rows.things}`) : []}>
          <span className="tabular-nums">
            {rows.total}{" "}
            <span className={cn(folded && "sr-only")}>{rows.things}</span>
          </span>
        </Told>
      )}
    </div>
  );
}

function Dot({
  tone,
  moves,
  label,
}: {
  tone: Tone;
  moves: boolean;
  label?: string;
}) {
  return (
    <StatusDot
      tone={tone}
      pulse={moves && tone !== "error"}
      {...(label !== undefined && { label })}
    />
  );
}

function Told({
  lines,
  children,
}: {
  lines: readonly string[];
  children: ReactNode;
}) {
  if (lines.length === 0) return children;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent className="wrap-anywhere whitespace-pre-line">
        {lines.join("\n")}
      </TooltipContent>
    </Tooltip>
  );
}
