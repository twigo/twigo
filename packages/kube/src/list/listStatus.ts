import {
  isRefused,
  type Column,
  type HealthUnread,
  type ListQuery,
  type Parts,
  type PodsJoin,
  type ValueCount,
  type ViewState,
} from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import { Changes } from "@twigo/workbench";
import { caused, errorLabel } from "./errorWords";

export interface ListStatus {
  readonly title: string;
  /** What its rows answer, which trails a new scope or filter until their first batch. */
  readonly query: ListQuery | undefined;
  readonly total: number;
  readonly status: ViewState;
  readonly parts: Parts;
  readonly columns: readonly Column[];
  /** Rows per value of the list's status column, when it has one. */
  readonly counts: readonly ValueCount[];
  /** Whether the list reads the pods of its rows, where its kind owns pods. */
  readonly joined: PodsJoin | null;
  /** The rows an extension's rule could not tell the health of. */
  readonly healthUnread: HealthUnread | null;
}

/** What each open list editor shows, by URI, for its strip and the side bar. */
export class ListStatuses {
  readonly changes = new Changes();
  readonly #lists = new Map<string, ListStatus>();

  get(uri: string): ListStatus | undefined {
    return this.#lists.get(uri);
  }

  set(uri: string, status: ListStatus | undefined): void {
    const before = this.#lists.get(uri);
    if (status && before && same(before, status)) return;
    if (status) this.#lists.set(uri, status);
    else this.#lists.delete(uri);
    this.changes.emit();
  }
}

export function leavesOut({ unready }: Parts): boolean {
  return unready.some(({ shown }) => !shown);
}

export function stateLabel(status: ViewState): string {
  switch (status.state) {
    case "queued":
      return "Waiting for a stream slot";
    case "connecting":
      return status.cause ? `Connecting${caused(status.cause)}` : "Connecting…";
    case "syncing":
      return `Loading · ${status.loaded.toLocaleString("en")}`;
    case "relisting":
      return "Relisting…";
    case "stale":
      return `No updates · reconnecting${caused(status.cause)}`;
    case "ready":
      return "Ready";
    case "forbidden":
      return "Forbidden";
    case "unauthorized":
      return "Unauthorized";
    case "error":
      return errorLabel(status.error);
  }
}

/** Amber is for what waits on something that failed or ran out, and never for a list that only takes its time. */
export function stateTone(status: ViewState): Tone {
  if (isRefused(status)) return "error";
  const waits =
    status.state === "queued" ||
    status.state === "stale" ||
    (status.state === "connecting" && status.cause !== undefined);
  return waits ? "warn" : "idle";
}

/** The line over a list's skeleton, once its cluster has said why it does not answer; none while it only takes its time. */
export function waitingLine(status: ViewState): string | undefined {
  return status.state === "connecting" && status.cause
    ? stateLabel(status)
    : undefined;
}

/** What shows of a list is the same, so that a batch that changes only a measure repaints neither its strip nor the side bar. */
function same(a: ListStatus, b: ListStatus): boolean {
  return (
    a.title === b.title &&
    a.query === b.query &&
    a.total === b.total &&
    a.columns === b.columns &&
    a.counts === b.counts &&
    a.parts === b.parts &&
    a.healthUnread === b.healthUnread &&
    JSON.stringify(a.joined) === JSON.stringify(b.joined) &&
    JSON.stringify(a.status) === JSON.stringify(b.status)
  );
}
