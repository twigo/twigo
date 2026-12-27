import type { Backend } from "./backend";
import { IpcError } from "./error";
import type { Frames } from "./frames";
import { isHelmList, releaseListQuery } from "./helm";
import type {
  Column,
  HealthUnread,
  Item,
  Largest,
  ListBatch,
  ListQuery,
  Parts,
  PodsJoin,
  Row,
  RowGroup,
  RowId,
  Run,
  SetWindow,
  ValueCount,
  ViewState,
} from "./generated";
import type { ServedMetrics } from "./metrics";
import { Stream, type Ask } from "./stream";

export interface ListSnapshot {
  readonly seq: number;
  /** The number of the view the latest batch reflects: the query `ListView.queryOf` returns. */
  readonly view: number;
  readonly total: number;
  readonly columns: readonly Column[];
  /** Index of `items[0]` in the whole sequence of items. */
  readonly start: number;
  /** The window's items: captions, groups and rows. */
  readonly items: readonly Item[];
  /** The rows the items name. */
  readonly rows: ReadonlyMap<RowId, Row>;
  /** The groups the items name, by id. */
  readonly groups: ReadonlyMap<string, RowGroup>;
  /** The whole sequence, as runs of alike items. */
  readonly runs: readonly Run[];
  /** The largest CPU and Memory a measure compares with, once the list has metric columns. */
  readonly largest: Largest | null;
  readonly status: ViewState;
  /** The upstreams the list reads and those not ready, as the latest batch that said so has them. */
  readonly parts: Parts;
  /** The matching rows per value of the query's `countBy` column. */
  readonly counts: readonly ValueCount[];
  /** Column indexes of the cells the latest batch changed, by row. */
  readonly changed: ReadonlyMap<RowId, readonly number[]>;
  /** The same for a workload's row, by its group's id. */
  readonly changedGroups: ReadonlyMap<string, readonly number[]>;
  /** Whether the Metrics API answers, once the list has metric columns. */
  readonly metrics: ServedMetrics | null;
  /** For a list of a kind that owns pods, whether it reads their pods, once it has said. */
  readonly joined: PodsJoin | null;
  /** The rows an extension's rule could not tell the health of, none of them once it told every one. */
  readonly healthUnread: HealthUnread | null;
  /** The filter text asked last, where Rust refused it. */
  readonly textRefused: TextRefusal | null;
}

/** A filter text Rust refused, why, and the one the rows still answer. */
export interface TextRefusal {
  readonly text: string;
  readonly kept: string;
  readonly error: IpcError;
}

/** What a list says of its parts until a batch names them, and once it has failed. */
const ONE_PART: Parts = { count: 1, unready: [], omitted: 0 };

/** Before the first batch. */
export const INITIAL_SNAPSHOT: ListSnapshot = {
  seq: 0,
  view: 0,
  total: 0,
  columns: [],
  start: 0,
  items: [],
  rows: new Map(),
  groups: new Map(),
  runs: [],
  largest: null,
  status: { state: "connecting" },
  parts: ONE_PART,
  counts: [],
  changed: new Map(),
  changedGroups: new Map(),
  metrics: null,
  joined: null,
  healthUnread: null,
  textRefused: null,
};

/** Where a query reads, and any of the rest it sets. */
type ListQueryInit = Pick<ListQuery, "space" | "gvr" | "namespaced"> & {
  [K in Exclude<keyof ListQuery, "space" | "gvr" | "namespaced">]?:
    ListQuery[K] | undefined;
};

/** The one place a `ListQuery` is built: what `init` leaves out is none. */
export function listQuery(init: ListQueryInit): ListQuery {
  return {
    space: init.space,
    gvr: init.gvr,
    namespaced: init.namespaced,
    namespaces: init.namespaces ?? [],
    labelSelector: init.labelSelector ?? null,
    fieldSelector: init.fieldSelector ?? null,
    owners: init.owners ?? null,
    text: init.text ?? null,
    nameOnly: init.nameOnly ?? false,
    columns: init.columns ?? null,
    sort: init.sort ?? null,
    countBy: init.countBy ?? null,
    groupBy: init.groupBy ?? null,
    values: init.values ?? null,
    annotated: init.annotated ?? false,
  };
}

/** The part of a query that a list changes in place (ARCHITECTURE 3.4). */
export type ViewQuery = Pick<
  ListQuery,
  "text" | "columns" | "sort" | "countBy" | "groupBy" | "values"
>;

export function viewOf(query: ListQuery): ViewQuery {
  const { text, columns, sort, countBy, groupBy, values } = query;
  return { text, columns, sort, countBy, groupBy, values };
}

/** What a list reads beyond its rows, as its window says. */
export type ListReads = Readonly<Pick<SetWindow, "metrics" | "seen">>;

export const READS_NOTHING: ListReads = { metrics: false, seen: false };

type WindowAsk = Readonly<Omit<SetWindow, "id">>;

/**
 * One list subscription (ARCHITECTURE 3.4, 3.5), over the stream every
 * subscription shares.
 *
 * Its view changes in place: `setView` numbers each change and sends it, and
 * the snapshot's `view` is that of the latest batch, so `queryOf` says which
 * query the rows on screen answer until the first batch of a change comes.
 */
export class ListView extends Stream<ListBatch, ListSnapshot> {
  #window: [number, number] | undefined;
  #reads = READS_NOTHING;
  /** The queries asked, by view number, from the one the rows on screen answer. */
  readonly #queries = new Map<number, ListQuery>();
  #asked = 0;
  /** Why Rust refused the latest view, until another is asked: the status batches cannot clear. */
  #refused: IpcError | undefined;
  #textRefused: TextRefusal | undefined;
  readonly #views: Ask<{ view: number; query: ViewQuery }>;
  readonly #windows: Ask<WindowAsk>;

  /**
   * `metrics` is what the list this one replaces last said, which a view of
   * the same list starts with: Rust's view says none until a scope of its
   * window has answered.
   */
  constructor(
    backend: Backend,
    frames: Frames,
    query: ListQuery,
    metrics: ServedMetrics | null = null,
  ) {
    super(
      {
        open: (onBatch) =>
          isHelmList(query.gvr)
            ? backend.subscribe(
                "helm_list_subscribe",
                releaseListQuery(query),
                onBatch,
              )
            : backend.subscribe("list_subscribe", query, onBatch),
        ack: (id, seq) => backend.invoke("list_ack", { id, seq }),
        close: (id) => backend.invoke("list_unsubscribe", id),
        what: "list",
      },
      frames,
      metrics === null ? INITIAL_SNAPSHOT : { ...INITIAL_SNAPSHOT, metrics },
    );
    this.#queries.set(0, query);
    this.#views = this.ask({
      sent: { view: 0, query: viewOf(query) },
      same: (a, b) => a.view === b.view,
      send: (id, { view, query }) =>
        backend.invoke("list_set_view", { id, view, ...query }),
      refused: (error, { view }) => {
        this.#refuse(view, error);
      },
    });
    this.#windows = this.ask<WindowAsk>({
      sent: undefined,
      same: (a, b) =>
        a.start === b.start &&
        a.end === b.end &&
        a.metrics === b.metrics &&
        a.seen === b.seen,
      send: (id, window) =>
        backend.invoke("list_set_window", { id, ...window }),
    });
  }

  /** The query the rows of `view`, a snapshot's, answer. */
  queryOf(view: number): ListQuery | undefined {
    return this.#queries.get(view);
  }

  /**
   * Changes the view part of the query on the subscription it has: the rows
   * on screen stay until the first batch that names the change. A text Rust
   * refuses leaves them as they are, and any other refusal leaves the list in
   * error until the next change.
   */
  setView(view: ViewQuery): void {
    const asked = this.#queries.get(this.#asked);
    if (!asked || JSON.stringify(viewOf(asked)) === JSON.stringify(view))
      return;
    const next = { ...asked, ...view };
    this.#asked++;
    this.#queries.set(this.#asked, next);
    this.#refused = undefined;
    this.#textRefused = undefined;
    this.#views.set({ view: this.#asked, query: viewOf(next) });
  }

  /** The rows from `start` up to `end` (exclusive), overscan included. */
  setWindow(start: number, end: number): void {
    this.#window = [start, end];
    this.#windows.set({ start, end, ...this.#reads });
  }

  /**
   * Whether the list reads its metric columns now (ARCHITECTURE 3.6), and
   * whether anybody sees it, without which it reads no reasons (3.4). They
   * ride with the window, so a change sends the window again and never opens
   * a new subscription.
   */
  setReads(reads: ListReads): void {
    this.#reads = reads;
    if (this.#window) this.setWindow(...this.#window);
  }

  protected next(
    batch: ListBatch,
    previous: ListSnapshot,
  ): ListSnapshot | IpcError {
    if (batch.metrics === "absent")
      return new IpcError("internal.ipc", "a list was told metrics are absent");
    const items = batch.window?.items ?? previous.items;
    const rows = batch.window ? new Map<RowId, Row>() : new Map(previous.rows);
    const groups = batch.window
      ? new Map<string, RowGroup>()
      : new Map(previous.groups);
    if (batch.window) {
      for (const item of items) {
        if (typeof item === "string") {
          const row = previous.rows.get(item);
          if (row) rows.set(item, row);
        } else if ("group" in item) {
          const group = previous.groups.get(item.group);
          if (group) groups.set(item.group, group);
        }
      }
    }
    const changed = new Map<RowId, number[]>();
    for (const row of batch.upserts) {
      noteChanges(changed, row.id, rows.get(row.id), row);
      rows.set(row.id, row);
    }
    const changedGroups = new Map<string, number[]>();
    for (const group of batch.groups) {
      noteChanges(
        changedGroups,
        group.id,
        groups.get(group.id)?.workload?.row,
        group.workload?.row,
      );
      groups.set(group.id, group);
    }
    for (const view of this.#queries.keys()) {
      if (view < batch.view) this.#queries.delete(view);
    }
    return {
      seq: batch.seq,
      view: batch.view,
      total: batch.total,
      columns: batch.columns ?? previous.columns,
      start: batch.window?.start ?? previous.start,
      items,
      // A map the batch brings nothing for stays, and so does what is worked out from it.
      rows: batch.window || batch.upserts.length > 0 ? rows : previous.rows,
      groups:
        batch.window || batch.groups.length > 0 ? groups : previous.groups,
      runs: batch.runs ?? previous.runs,
      largest: batch.largest ?? previous.largest,
      status: this.#refused
        ? { state: "error", error: this.#refused }
        : batch.status,
      parts: batch.parts ?? previous.parts,
      counts: batch.counts ?? previous.counts,
      changed,
      changedGroups,
      metrics: batch.metrics ?? previous.metrics,
      joined: batch.joined ?? previous.joined,
      healthUnread: batch.health_unread ?? previous.healthUnread,
      textRefused: this.#textRefused ?? null,
    };
  }

  protected failed(error: IpcError, previous: ListSnapshot): ListSnapshot {
    return { ...super.failed(error, previous), parts: ONE_PART };
  }

  #refuse(view: number, error: IpcError): void {
    if (view !== this.#asked) return;
    const snapshot = this.getSnapshot();
    if (error.code === "filter.invalid-regex") {
      this.#textRefused = {
        error,
        text: this.#queries.get(view)?.text ?? "",
        kept: this.#queries.get(snapshot.view)?.text ?? "",
      };
      this.publish({ ...snapshot, textRefused: this.#textRefused });
      return;
    }
    this.#refused = error;
    this.publish({ ...snapshot, status: { state: "error", error } });
  }
}

function noteChanges(
  changed: Map<string, number[]>,
  id: string,
  before: Row | undefined,
  after: Row | undefined,
): void {
  if (!before || !after) return;
  const cells: number[] = [];
  for (let i = 0; i < after.cells.length; i++) {
    if (before.cells[i] !== after.cells[i]) cells.push(i);
  }
  if (cells.length > 0) changed.set(id, cells);
}
