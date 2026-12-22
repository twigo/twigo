import type {
  Column,
  ListQuery,
  Parts,
  PodsJoin,
  ValueCount,
  ViewState,
} from "@twigo/protocol";
import { Changes } from "@twigo/workbench";
import { caused } from "./errorWords";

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
}

/** What each open list editor shows, by URI, for the status bar, the side bar and its own title. */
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

export function stateLabel(status: ViewState): string | undefined {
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
    case "forbidden":
    case "unauthorized":
    case "error":
      return undefined;
  }
}

/** The line over a list's skeleton, once its cluster has said why it does not answer; none while it only takes its time. */
export function waitingLine(status: ViewState): string | undefined {
  return status.state === "connecting" && status.cause
    ? stateLabel(status)
    : undefined;
}

/** What shows of a list is the same, so that a batch that changes only a measure repaints neither the status bar nor the side bar. */
function same(a: ListStatus, b: ListStatus): boolean {
  return (
    a.title === b.title &&
    a.query === b.query &&
    a.total === b.total &&
    a.columns === b.columns &&
    a.counts === b.counts &&
    a.parts === b.parts &&
    JSON.stringify(a.joined) === JSON.stringify(b.joined) &&
    JSON.stringify(a.status) === JSON.stringify(b.status)
  );
}
