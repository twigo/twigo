import { memo, useState } from "react";
import type { Change, Changes, ObjectRef } from "@twigo/protocol";
import { cn, STAGE_COPIES, useClientWidth } from "@twigo/ui";
import {
  ErrorMessage,
  isClusterFailure,
  useClusterLine,
} from "@twigo/workbench";
import { useFits } from "../object/pageStage";
import { Age } from "../object/values";

const CAUSE = "Pods began to fail after this change";

const ROW =
  "grid items-baseline gap-x-3 border-b border-border-subtle py-[7px]";
const FOLDED = "grid-cols-[minmax(0,1fr)_4.5rem]";
const WIDE = "grid-cols-[7rem_minmax(0,1fr)_minmax(12rem,max-content)_4.5rem]";
const WIDEST = "grid-cols-[7rem_max-content_minmax(12rem,max-content)_4.5rem]";

/** The room and the widest row are two widths that each round to a pixel. */
const ROUNDED = 1;

/**
 * The writes of the last hour into the space's workloads, the newest first
 * (ARCHITECTURE 4.1): what each did, where, who wrote it and when, and the
 * write after which a cause began marked in the error tone.
 */
export const WhatChanged = memo(function WhatChanged({
  changes,
}: {
  changes: Changes;
}) {
  const lined = useClusterLine();
  const [room, setRoom] = useState<HTMLElement | null>(null);
  const [widest, setWidest] = useState<HTMLElement | null>(null);
  const natural = useClientWidth(widest);
  const wide = useFits(
    useClientWidth(room),
    natural > 0 ? natural + ROUNDED : 0,
  );
  return (
    <section
      aria-label="What changed · last hour"
      className="relative grid gap-2"
    >
      <h2 className="text-2xs font-semibold text-support">
        What changed · last hour
      </h2>
      {changes.state === "read" && changes.writes.length > 0 && (
        <>
          <ul
            ref={setRoom}
            data-stage={wide ? "wide" : "folded"}
            className="grid"
          >
            {changes.writes.map((change) => (
              <Row key={keyOf(change)} change={change} wide={wide} />
            ))}
          </ul>
          <div aria-hidden inert className={STAGE_COPIES}>
            <div ref={setWidest} className="w-max">
              {changes.writes.map((change) => (
                <div key={keyOf(change)} className={cn("grid gap-x-3", WIDEST)}>
                  <Workload
                    workload={change.workload}
                    className="col-start-2"
                  />
                  <Manager manager={change.manager} className="col-start-3" />
                </div>
              ))}
            </div>
          </div>
          <p className="text-xs text-support">
            {changes.total > changes.writes.length && `${count(changes)} `}
            The API server keeps each manager's last write only, so an earlier
            write of the same manager is not here.
          </p>
        </>
      )}
      {changes.state === "read" && changes.writes.length === 0 && (
        <p className="text-xs text-support">
          {changes.refused
            ? "No write was found in the lists that were read."
            : "No workload was written in the last hour."}
        </p>
      )}
      {changes.state === "read" &&
        changes.refused &&
        !(lined && isClusterFailure(changes.refused.code)) && (
          <p className="text-xs text-support">
            <ErrorMessage
              error={changes.refused}
              lead="Some writes may be missing: "
            />
          </p>
        )}
      {changes.state === "reading" && (
        <p className="text-xs text-support">Not read yet.</p>
      )}
      {changes.state === "refused" && (
        <p className="text-xs text-support">
          {lined && isClusterFailure(changes.error.code) ? (
            "Not read yet."
          ) : (
            <ErrorMessage error={changes.error} lead="Not read: " />
          )}
        </p>
      )}
    </section>
  );
});

const keyOf = ({ workload, manager, at }: Change) =>
  `${workload.kind}/${workload.namespace ?? ""}/${workload.name}/${manager}/${at}`;

/** How many writes the section shows: the newest and, for each cause, the write before it began, which may be older than the newest. */
function count({
  writes,
  total,
}: {
  writes: readonly Change[];
  total: number;
}): string {
  const of = `${String(writes.length)} of ${total.toLocaleString("en")} are shown`;
  return writes.some((write) => write.cause)
    ? `${of}, the newest and the write before each cause.`
    : `The newest ${of}.`;
}

function Workload({
  workload,
  className,
}: {
  workload: ObjectRef;
  className?: string;
}) {
  return (
    <span className={cn("min-w-0 truncate", className)} title={workload.kind}>
      {workload.name}
      {workload.namespace && (
        <span className="text-xs text-support"> {workload.namespace}</span>
      )}
    </span>
  );
}

function Manager({
  manager,
  className,
}: {
  manager: string;
  className: string;
}) {
  return (
    <span
      className={cn("truncate text-xs text-support", className)}
      title={manager}
    >
      by {manager}
    </span>
  );
}

function Row({ change, wide }: { change: Change; wide: boolean }) {
  return (
    <li
      title={change.cause ? CAUSE : undefined}
      className={cn(ROW, wide ? WIDE : FOLDED)}
    >
      <div
        className={cn(
          "min-w-0 items-baseline gap-2",
          wide ? "contents" : "flex",
        )}
      >
        <span
          className={
            change.cause
              ? "shrink-0 font-semibold text-error"
              : "shrink-0 text-content"
          }
        >
          {change.cause && <span className="sr-only">{CAUSE}: </span>}
          {change.revision === null ? "changed" : `revision ${change.revision}`}
        </span>
        <Workload workload={change.workload} />
      </div>
      <Manager
        manager={change.manager}
        className={wide ? "col-start-3 row-start-1" : "col-start-1 row-start-2"}
      />
      <span
        className={cn(
          "row-start-1 text-right text-xs",
          wide ? "col-start-4" : "col-start-2",
        )}
      >
        <Age at={change.at} suffix=" ago" />
      </span>
    </li>
  );
}
