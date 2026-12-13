import type { Backend } from "./backend";
import { IpcError } from "./error";
import type { Frames } from "./frames";
import { isHelmList, releaseListQuery } from "./helm";
import type {
  Cell,
  Column,
  ListBatch,
  ListQuery,
  Parts,
  PodsJoin,
  Row,
  RowGroup,
  RowId,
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
  /** Index of `ids[0]` in the whole sorted list. */
  readonly start: number;
  readonly ids: readonly RowId[];
  readonly rows: ReadonlyMap<RowId, Row>;
  readonly status: ViewState;
  /** The upstreams the list reads and those not ready, as the latest batch that said so has them. */
  readonly parts: Parts;
  /** The matching rows per value of the query's `countBy` column. */
  readonly counts: readonly ValueCount[];
  /** The query's `groupBy` groups, in group order. */
  readonly groups: readonly RowGroup[];
  /** Column indexes of the cells the latest batch changed, by row. */
  readonly changed: ReadonlyMap<RowId, readonly number[]>;
  /** Whether the Metrics API answers, once the list has metric columns. */
  readonly metrics: ServedMetrics | null;
  /** For a list of a kind that owns pods, whether it reads their pods, once it has said. */
  readonly joined: PodsJoin | null;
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
  ids: [],
  rows: new Map(),
  status: { state: "connecting" },
  parts: ONE_PART,
  counts: [],
  groups: [],
  changed: new Map(),
  metrics: null,
  joined: null,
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

interface WindowAsk {
  readonly start: number;
  readonly end: number;
  readonly metrics: boolean;
}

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
  #metrics = false;
  /** The queries asked, by view number, from the one the rows on screen answer. */
  readonly #queries = new Map<number, ListQuery>();
  #asked = 0;
  /** Why Rust refused the latest view, until another is asked: the status batches cannot clear. */
  #refused: IpcError | undefined;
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
        a.start === b.start && a.end === b.end && a.metrics === b.metrics,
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
   * on screen stay until the first batch that names the change, and a text
   * Rust refuses leaves the list in error until the next change.
   */
  setView(view: ViewQuery): void {
    const asked = this.#queries.get(this.#asked);
    if (!asked || JSON.stringify(viewOf(asked)) === JSON.stringify(view))
      return;
    const next = { ...asked, ...view };
    this.#asked++;
    this.#queries.set(this.#asked, next);
    this.#refused = undefined;
    this.#views.set({ view: this.#asked, query: viewOf(next) });
  }

  /** The rows from `start` up to `end` (exclusive), overscan included. */
  setWindow(start: number, end: number): void {
    this.#window = [start, end];
    this.#windows.set({ start, end, metrics: this.#metrics });
  }

  /**
   * Whether the list reads its metric columns now (ARCHITECTURE 3.6). It
   * rides with the window, so a change sends the window again and never
   * opens a new subscription.
   */
  setMetrics(metrics: boolean): void {
    this.#metrics = metrics;
    if (this.#window)
      this.#windows.set({
        start: this.#window[0],
        end: this.#window[1],
        metrics,
      });
  }

  protected next(
    batch: ListBatch,
    previous: ListSnapshot,
  ): ListSnapshot | IpcError {
    if (batch.metrics === "absent")
      return new IpcError("internal.ipc", "a list was told metrics are absent");
    const ids = batch.window?.ids ?? previous.ids;
    const rows = new Map<RowId, Row>();
    if (batch.window) {
      for (const id of ids) {
        const row = previous.rows.get(id);
        if (row) rows.set(id, row);
      }
    } else {
      for (const [id, row] of previous.rows) rows.set(id, row);
    }
    const changed = new Map<RowId, number[]>();
    for (const row of batch.upserts) {
      const before = rows.get(row.id);
      if (before) {
        const cells = changedCells(before.cells, row.cells);
        if (cells.length > 0) changed.set(row.id, cells);
      }
      rows.set(row.id, row);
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
      ids,
      rows,
      status: this.#refused
        ? { state: "error", error: this.#refused }
        : batch.status,
      parts: batch.parts ?? previous.parts,
      counts: batch.counts ?? previous.counts,
      groups: batch.groups ?? previous.groups,
      changed,
      metrics: batch.metrics ?? previous.metrics,
      joined: batch.joined ?? previous.joined,
    };
  }

  protected failed(error: IpcError, previous: ListSnapshot): ListSnapshot {
    return { ...super.failed(error, previous), parts: ONE_PART };
  }

  #refuse(view: number, error: IpcError): void {
    if (view !== this.#asked) return;
    this.#refused = error;
    this.publish({
      ...this.getSnapshot(),
      status: { state: "error", error },
    });
  }
}

function changedCells(
  before: readonly Cell[],
  after: readonly Cell[],
): number[] {
  const changed: number[] = [];
  for (let i = 0; i < after.length; i++) {
    if (before[i] !== after[i]) changed.push(i);
  }
  return changed;
}
