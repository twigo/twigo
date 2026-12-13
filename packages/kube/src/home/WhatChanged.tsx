import type { Change, Changes } from "@twigo/protocol";
import { ErrorMessage } from "@twigo/workbench";
import { Age } from "../object/values";

const CAUSE = "Pods began to fail after this change";

/**
 * The writes of the last hour into the space's workloads, the newest first
 * (ARCHITECTURE 4.1): what each did, where, who wrote it and when, and the
 * write after which a cause began marked in the error tone.
 */
export function WhatChanged({ changes }: { changes: Changes }) {
  return (
    <section aria-label="What changed · last hour" className="grid gap-2">
      <h2 className="text-2xs font-semibold text-support">
        What changed · last hour
      </h2>
      {changes.state === "read" && changes.writes.length > 0 && (
        <>
          <ul className="grid">
            {changes.writes.map((change) => (
              <Row
                key={`${change.workload.kind}/${change.workload.namespace ?? ""}/${change.workload.name}/${change.manager}/${change.at}`}
                change={change}
              />
            ))}
          </ul>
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
      {changes.state === "read" && changes.refused && (
        <p className="text-xs text-support">
          <ErrorMessage
            error={changes.refused}
            lead="Some lists were not read: "
          />
        </p>
      )}
      {changes.state === "reading" && (
        <p className="text-xs text-support">Not read yet.</p>
      )}
      {changes.state === "refused" && (
        <p className="text-xs text-support">
          <ErrorMessage error={changes.error} lead="Not read: " />
        </p>
      )}
    </section>
  );
}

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

function Row({ change }: { change: Change }) {
  const { workload } = change;
  return (
    <li
      title={change.cause ? CAUSE : undefined}
      className="grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3 border-b border-border-subtle py-[7px] @xl:grid-cols-[7rem_minmax(0,1fr)_12rem_4.5rem]"
    >
      <div className="flex min-w-0 items-baseline gap-2 @xl:contents">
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
        <span className="min-w-0 truncate" title={workload.kind}>
          {workload.name}
          {workload.namespace && (
            <span className="text-xs text-support"> {workload.namespace}</span>
          )}
        </span>
      </div>
      <span className="col-start-1 row-start-2 truncate text-xs text-support @xl:col-start-3 @xl:row-start-1">
        by {change.manager}
      </span>
      <span className="col-start-2 row-start-1 text-right text-xs @xl:col-start-4">
        <Age at={change.at} suffix=" ago" />
      </span>
    </li>
  );
}
