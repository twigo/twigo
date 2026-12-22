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
import { isTrouble, type ListNote, type RowCount } from "./notes";

/** What gives up its words with the room: nothing, all but trouble, and trouble too. */
export const NOTES_FOLDS = [0, 1, 2] as const;
export type NotesFold = (typeof NOTES_FOLDS)[number];

/**
 * What a list says of itself before its filter, and how many rows it has.
 * Folded, the notes are the dot of the first, the worst, which has all of them
 * as its name, and the rows are their number; notes that begin with trouble
 * fold last. As a `copy` it is only the look, for the strip to measure.
 */
export function ListNotes({
  notes,
  rows,
  fold,
  copy = false,
  ref,
}: {
  notes: readonly ListNote[];
  rows: RowCount | undefined;
  fold: NotesFold;
  copy?: boolean;
  ref?: Ref<HTMLDivElement>;
}) {
  const [first] = notes;
  const folded = fold > 0;
  const dot = first && fold > (isTrouble(first) ? 1 : 0);
  const says = (...lines: (string | undefined)[]) =>
    copy ? [] : lines.filter((line) => line !== undefined);
  return (
    <div
      ref={ref}
      className="flex w-max shrink-0 items-center gap-3 px-1 text-xs whitespace-nowrap text-support"
    >
      {dot ? (
        <Told
          lines={says(...notes.flatMap(({ text, tooltip }) => [text, tooltip]))}
        >
          <span className="flex size-4 items-center justify-center">
            <Dot
              tone={first.tone ?? "idle"}
              moves={first.tone !== undefined && !copy}
              label={notes.map(({ text }) => text).join(", ")}
            />
          </span>
        </Told>
      ) : (
        notes.map(({ text, tone, tooltip }) => (
          <Told key={text} lines={says(tooltip)}>
            <span className="flex items-center gap-1.5">
              {tone && <Dot tone={tone} moves={!copy} />}
              <TonedText tone={tone ?? "idle"} className="tabular-nums">
                {text}
              </TonedText>
            </span>
          </Told>
        ))
      )}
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
