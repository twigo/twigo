import type { Cell, PodCounts, Row } from "@twigo/protocol";
import {
  cn,
  Measure,
  Shares,
  StatusLabel,
  TonedText,
  type Tone,
} from "@twigo/ui";
import { humanDuration } from "@twigo/utils";
import { ageRole, printedAge, printedAt, restartedRecently } from "../age";
import { IN_FLIGHT, type ColumnRule } from "../columns";
import { CutWord } from "../helm/CutWord";
import { ProblemWord } from "../helm/ProblemWord";
import { RequestFailed } from "../helm/RequestFailed";
import { UNREADABLE } from "../helm/status";
import { ObjectName } from "../ObjectName";
import { Quantity } from "../Quantity";
import { isTabular } from "../tabular";
import { useNowAs } from "../useNow";
import { measureText } from "./metrics";

/** A column as the grid draws it: where its cells are and how they read. */
export interface ShownColumn {
  readonly name: string;
  /** Where the column's cells are in a row. */
  readonly index: number;
  readonly rule: ColumnRule;
  /** A column that left for this one, whose value reads before this one's. */
  readonly merged?: ShownColumn;
  /** Where the cell is of how many times the column's text has been said. */
  readonly times?: number;
  /**
   * Where the ratio is that stands beside the shares of a row that says how
   * its pods stand: a cell of those ready, over one of those wanted where the
   * first says no total.
   */
  readonly pods?: { readonly ready: number; readonly wanted?: number };
  /** What its cells draw beside their figure, which leaves before the column does. */
  readonly beside?: Beside;
  /** What stands beside the figure has no room. */
  readonly bare?: true;
}

/**
 * A picture beside the figure of a column's cells: the shares of pods, or a
 * measure's track. It shows while the column has `least` px and leaves in the
 * place `drop` gives it, and the figure alone then takes `narrow` px.
 */
interface Beside {
  readonly least: number;
  readonly narrow: number;
  readonly drop: number;
}

/** A cell's text as the server gave it. */
function cellText(cell: Cell): string {
  return cell === null ? "" : String(cell);
}

function ratioOf(
  { cells }: Row,
  { ready, wanted }: NonNullable<ShownColumn["pods"]>,
): string {
  const text = cellText(cells[ready] ?? null);
  return wanted === undefined
    ? text
    : `${text}/${cellText(cells[wanted] ?? null)}`;
}

/** An Age from the row's creation, which ticks in a component of its own and draws again only when its text or its role changes, so neither its row nor the grid renders every second. */
function Age({ created }: { created: string }) {
  const at = Date.parse(created);
  const text = useNowAs((now) => humanDuration(now - at));
  const role = useNowAs((now) => ageRole(now - at));
  return <span className={role}>{text}</span>;
}

/**
 * A duration the server printed, such as a CronJob's Last Schedule, drawn
 * from the moment it stands for, so it grows as an Age does.
 */
function Since({ text, received }: { text: string; received: string }) {
  const at = printedAt(received, text);
  const shown = useNowAs((now) => {
    const age = printedAge(at, now);
    return age === undefined ? text : humanDuration(age);
  });
  return <>{shown}</>;
}

/**
 * A cell by its column's rule (ARCHITECTURE 4.4): data stays near-monochrome.
 * `tone` is the row's, from its health. A row has one alarm: a ratio beside a
 * toned status word (`statusToned`) is plain, and `alarmed` says that the row
 * has its alarm already (`raisesAlarm`). `finished` says that the row's object
 * ran to completion, so its ratio is not short. With `max`, the largest of
 * its list, a measure draws its share of it.
 */
export function CellView({
  row,
  column,
  tone: rowTone,
  alarmed,
  finished,
  statusToned,
  problem,
  max,
}: {
  row: Row;
  column: ShownColumn;
  tone: Tone | undefined;
  alarmed: boolean;
  finished: boolean;
  statusToned: boolean;
  /** The code in the row's Problem column: why its object cannot be read, which its status says in place of its word, or why a request for it failed, which a mark beside the word says. */
  problem?: string | undefined;
  max?: number | undefined;
}) {
  const { rule, pods, bare = false } = column;
  // Alone, a ratio of none says less than the word its rule draws.
  if (pods && row.pods && !(bare && live(row.pods) === 0))
    return (
      <Pods
        counts={row.pods}
        ratio={ratioOf(row, pods)}
        tone={rowTone}
        bare={bare}
      />
    );
  if (rule.cell === "cpu" || rule.cell === "memory") {
    const value = row.cells[column.index] ?? null;
    const measured = measureText(rule.cell, value);
    const figure =
      measured === undefined ? (
        <span className="text-quiet">–</span>
      ) : (
        <Quantity text={measured} />
      );
    return max === undefined || bare ? (
      figure
    ) : (
      <Measure value={typeof value === "number" ? value : undefined} max={max}>
        {figure}
      </Measure>
    );
  }
  if (rule.cell === "age") {
    return row.created ? (
      <Age created={row.created} />
    ) : (
      <span className="text-quiet" />
    );
  }
  const text =
    pods?.wanted === undefined
      ? cellText(row.cells[column.index] ?? null)
      : ratioOf(row, pods);
  if (text === "<none>" || text === "")
    return <span className="text-quiet">{text}</span>;
  switch (rule.cell) {
    case "name":
      return <ObjectName name={text} generated={row.generated} />;
    case "status": {
      if (rule.word && problem !== undefined && text === UNREADABLE)
        return <ProblemWord code={problem} />;
      const tone = rule.tone?.(text);
      const merged = column.merged && (
        <>
          <span className={cn(column.merged.rule.figures && "tabular-nums")}>
            <CellView
              row={row}
              column={column.merged}
              tone={rowTone}
              alarmed={alarmed}
              finished={finished}
              statusToned={statusToned}
            />
          </span>{" "}
        </>
      );
      const shown = !tone ? (
        <>
          {merged}
          {pods && rowTone !== undefined && (
            <>
              <TonedText tone={rowTone} className="font-semibold tabular-nums">
                {ratioOf(row, pods)}
              </TonedText>{" "}
            </>
          )}
          {rule.recedes ? <span className="text-support">{text}</span> : text}
        </>
      ) : (
        <StatusLabel
          tone={tone}
          pulse={IN_FLIGHT.test(text)}
          className="max-w-full align-top font-semibold"
        >
          {merged ? (
            <span>
              {merged}
              {text}
            </span>
          ) : rule.cutInMiddle ? (
            <CutWord text={text} />
          ) : (
            text
          )}
        </StatusLabel>
      );
      return rule.word && problem !== undefined ? (
        <RequestFailed code={problem} what="this release's latest revision">
          {shown}
        </RequestFailed>
      ) : (
        shown
      );
    }
    case "ratio":
      if (rule.followsRow && rowTone !== undefined)
        return (
          <TonedText tone={rowTone} className="font-semibold">
            {text}
          </TonedText>
        );
      if (!finished && !statusToned && rule.tone?.(text))
        return <TonedText tone={rowTone ?? "warn"}>{text}</TonedText>;
      return rule.recedes && rowTone === undefined ? (
        <span className="text-support">{text}</span>
      ) : (
        text
      );
    case "restarts":
      return (
        <Restarts
          text={text}
          received={row.received}
          ticks={rule.ticks}
          alarmed={alarmed || finished}
        />
      );
    case "since":
      return <Since text={text} received={row.received} />;
    case "reason": {
      const times = Number(cellText(row.cells[column.times ?? -1] ?? null));
      return (
        <>
          {rowTone === undefined ? (
            text
          ) : (
            <TonedText tone={rowTone} className="font-semibold">
              {text}
            </TonedText>
          )}
          {times > 1 && <span className="text-support"> ×{times}</span>}
        </>
      );
    }
    case "chart": {
      const [, name = text, version] =
        /^(.*?)-(\d+\.\d+\.\d+.*)$/.exec(text) ?? [];
      return version === undefined ? (
        text
      ) : (
        <>
          {name}
          <span className="text-support">-{version}</span>
        </>
      );
    }
    // Discovery says which kind it names, which the list draws.
    case "object":
    case "text": {
      const tabular = !rule.figures && isTabular(text);
      const support = rule.secondary || (rule.recedes && rowTone === undefined);
      return support || rule.identifier || tabular ? (
        <span
          className={cn(
            support && "text-support",
            rule.identifier && "ident",
            tabular && "tabular-nums",
          )}
        >
          {text}
        </span>
      ) : (
        text
      );
    }
  }
}

const live = ({ failing, pending, healthy }: PodCounts): number =>
  failing + pending + healthy;

/** How an object's pods stand: a share for each health unless `bare`, then how many are healthy of those that have not finished. */
function Pods({
  counts,
  ratio,
  tone,
  bare,
}: {
  counts: PodCounts;
  ratio: string;
  tone: Tone | undefined;
  bare: boolean;
}) {
  const { failing, pending, healthy, finished } = counts;
  return (
    <span className="flex items-center gap-2">
      {!bare && (
        <Shares
          counts={{
            error: failing,
            warn: pending,
            ok: healthy,
            idle: finished,
          }}
        />
      )}
      {live(counts) === 0 ? (
        finished > 0 && <span className="sr-only">{finished} finished</span>
      ) : tone ? (
        <TonedText tone={tone} className="font-semibold tabular-nums">
          {ratio}
        </TonedText>
      ) : (
        <span className="text-support tabular-nums">{ratio}</span>
      )}
    </span>
  );
}

/**
 * A restart count and how long ago the last was, the count in a column of
 * its own, the age growing from the moment the server printed it where the
 * column `ticks`, else as printed. A restart within the hour is news, in the
 * warning tone unless the row already raises an alarm, a row having one, or
 * its object ran to completion, when nothing in it is news any more.
 */
function Restarts({
  text,
  received,
  ticks,
  alarmed,
}: {
  text: string;
  received: string;
  ticks: boolean;
  alarmed: boolean;
}) {
  const match = /^(\d+)(?: \((.+) ago\))?$/.exec(text);
  const [, count = text, ago] = match ?? [];
  const at = ticks && ago !== undefined ? printedAt(received, ago) : undefined;
  const shown = useNowAs((now) => {
    const age = printedAge(at, now);
    return age === undefined ? ago : humanDuration(age);
  });
  const recent = useNowAs((now) => {
    const age = printedAge(at, now);
    return !alarmed && age !== undefined && restartedRecently(age);
  });
  return (
    <>
      <span
        className={cn(
          "inline-block min-w-[3ch] text-right",
          count === "0" && "text-quiet",
          recent && "text-warn-foreground",
        )}
      >
        {count}
      </span>
      {shown && (
        <span
          className={cn(
            "ml-2",
            recent ? "text-warn-foreground" : "text-support",
          )}
        >
          {shown} ago
        </span>
      )}
    </>
  );
}
