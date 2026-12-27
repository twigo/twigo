import type { ReactNode, Ref } from "react";
import {
  cn,
  LinkButton,
  StatusDot,
  TonedText,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  type Tone,
} from "@twigo/ui";
import { Held, useHandOnFocus } from "@twigo/workbench";
import {
  isTrouble,
  type ListNote,
  type NotesFold,
  type RowCount,
} from "./notes";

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
          className="flex size-4 items-center justify-center"
        >
          <Dot
            tone={first.tone ?? "idle"}
            moves={first.tone !== undefined && !copy}
            label={notes.map(({ text }) => text).join(", ")}
          />
        </Told>
      ) : (
        notes.map(({ text, tone, tooltip, open }, index) =>
          open ? (
            <Held key={index}>
              <LinkButton onClick={open}>{text}</LinkButton>
            </Held>
          ) : (
            <Told
              key={index}
              lines={says(tooltip)}
              className="flex items-center gap-1.5"
            >
              {tone && <Dot tone={tone} moves={!copy} />}
              <TonedText tone={tone ?? "idle"} className="tabular-nums">
                {text}
              </TonedText>
            </Told>
          ),
        )
      )}
      {rows && (
        <Told
          lines={folded ? says(`${rows.total} ${rows.things}`) : []}
          className="tabular-nums"
        >
          {rows.total}{" "}
          <span className={cn(folded && "sr-only")}>{rows.things}</span>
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

/** Words with more to them, which hover and focus say. */
function Told({
  lines,
  className,
  children,
}: {
  lines: readonly string[];
  className: string;
  children: ReactNode;
}) {
  const ref = useHandOnFocus<HTMLSpanElement>();
  const more = lines.length > 0;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          ref={ref}
          {...(more && { tabIndex: 0 })}
          className={cn(
            className,
            "rounded-xs outline-none focus-visible:shadow-[var(--focus-ring)]",
          )}
        >
          {children}
        </span>
      </TooltipTrigger>
      {more && (
        <TooltipContent className="wrap-anywhere whitespace-pre-line">
          {lines.join("\n")}
        </TooltipContent>
      )}
    </Tooltip>
  );
}
