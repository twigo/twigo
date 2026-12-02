import { sameData } from "@twigo/utils";
import type { Backend } from "./backend";
import { toIpcError, type IpcError } from "./error";
import type { Frames } from "./frames";
import type {
  Histogram,
  LogBatch,
  LogEntries,
  LogMatches,
  LogPod,
  LogSource,
  LogView,
  LogWindow,
  OpenLogs,
  ViewState,
} from "./generated";
import { Stream, type Ask } from "./stream";

/**
 * What Rust holds a logs tab to (ARCHITECTURE 4.6), as the webview tells
 * it and the mock keeps it: the containers a tab follows at once
 * (twigo-sessions' `STREAMS`), the followed logs Twigo opens on one
 * cluster (twigo-kube's `Budgets::logs`, 3.2), and what a tab's buffer
 * holds at most, entries and bytes of their text in UTF-8 (twigo-sessions'
 * `LIMITS`).
 */
export const TAB_STREAMS = 10;
export const CLUSTER_STREAMS = 32;
export const LOG_LIMITS = { entries: 50_000, bytes: 16 * 2 ** 20 } as const;

export interface LogsSnapshot {
  readonly seq: number;
  readonly status: ViewState;
  readonly pods: readonly LogPod[] | undefined;
  /** Entries the view keeps, in or out of the window. */
  readonly total: number;
  readonly window: LogEntries | undefined;
  readonly matches: LogMatches | undefined;
  readonly histogram: Histogram | undefined;
  /** Entries the buffer's bound dropped. */
  readonly dropped: number;
  /**
   * Entries the view kept as they came since the session opened or its
   * source or view last changed, as of the batch's `changes`.
   */
  readonly arrived: number;
  /** The source and view changes Rust had applied when it made the batch. */
  readonly changes: number;
  /**
   * Whether the batch reflects every source and view change sent and not
   * refused; until then its matches may be an earlier search's.
   */
  readonly settled: boolean;
  /**
   * Why Rust refused the source or view last sent, as a filter that is no
   * regex; it keeps the one it had, so the lines show that one until a
   * change is taken.
   */
  readonly refused: IpcError | undefined;
}

export const INITIAL_LOGS: LogsSnapshot = {
  seq: 0,
  status: { state: "connecting" },
  pods: undefined,
  total: 0,
  window: undefined,
  matches: undefined,
  histogram: undefined,
  dropped: 0,
  arrived: 0,
  changes: 0,
  settled: true,
  refused: undefined,
};

/**
 * One logs tab's session (ARCHITECTURE 4.6) over the stream every
 * subscription shares: the buffer lives in Rust, which merges the entries in
 * time order and sends the window's.
 */
export class LogsSession extends Stream<LogBatch, LogsSnapshot> {
  readonly #backend: Backend;
  readonly #sources: Ask<LogSource>;
  readonly #views: Ask<LogView>;
  readonly #windows: Ask<LogWindow>;
  /** Source and view changes sent and not refused, as Rust counts those it applied. */
  #changes = 0;
  readonly #refusals: {
    source: IpcError | undefined;
    view: IpcError | undefined;
  } = { source: undefined, view: undefined };

  constructor(backend: Backend, frames: Frames, request: OpenLogs) {
    super(
      {
        open: (onBatch) => backend.subscribe("logs_open", request, onBatch),
        ack: (id, seq) => backend.invoke("logs_ack", { id, seq }),
        close: (id) => backend.invoke("logs_close", id),
        what: "logs session",
      },
      frames,
      INITIAL_LOGS,
    );
    this.#backend = backend;
    this.#sources = this.ask({
      sent: request.source,
      same: sameData,
      send: (id, source) =>
        this.#counted("source", () =>
          backend.invoke("logs_set_source", { id, source }),
        ),
    });
    this.#views = this.ask({
      sent: request.view,
      same: sameData,
      send: (id, view) =>
        this.#counted("view", () =>
          backend.invoke("logs_set_view", { id, view }),
        ),
    });
    this.#windows = this.ask<LogWindow>({
      sent: undefined,
      same: sameData,
      send: (id, window) => backend.invoke("logs_set_window", { id, window }),
    });
  }

  setSource(source: LogSource): void {
    this.#sources.set(source);
  }

  setView(view: LogView): void {
    this.#views.set(view);
  }

  setWindow(window: LogWindow): void {
    this.#windows.set(window);
  }

  /** Saves the lines through a save dialog: the path, or null when the person cancels. */
  download(filtered: boolean): Promise<string | null> {
    return this.id().then((id) =>
      this.#backend.invoke("logs_download", { id, filtered }),
    );
  }

  protected next(batch: LogBatch, previous: LogsSnapshot): LogsSnapshot {
    return {
      seq: batch.seq,
      status: batch.status,
      pods: batch.pods ?? previous.pods,
      total: batch.total,
      window: batch.window ?? previous.window,
      matches: batch.matches ?? previous.matches,
      histogram: batch.histogram ?? previous.histogram,
      dropped: batch.dropped,
      arrived: batch.arrived,
      changes: batch.changes,
      settled: batch.changes === this.#changes,
      refused: previous.refused,
    };
  }

  /** Counts a source or view change from the moment it is sent, and until Rust takes or refuses it. */
  #counted(
    kind: "source" | "view",
    send: () => Promise<unknown>,
  ): Promise<void> {
    this.#changes++;
    this.#refresh();
    return send().then(
      () => {
        this.#refuse(kind, undefined);
      },
      (error: unknown) => {
        this.#changes--;
        this.#refuse(kind, toIpcError(error));
      },
    );
  }

  /** Each kind stays refused until a change of its own is taken. */
  #refuse(kind: "source" | "view", error: IpcError | undefined): void {
    this.#refusals[kind] = error;
    this.#refresh();
  }

  /** Publishes what the changes sent, taken and refused make of the last batch. */
  #refresh(): void {
    const refused = this.#refusals.view ?? this.#refusals.source;
    const now = this.getSnapshot();
    const settled = now.changes === this.#changes;
    if (now.refused !== refused || now.settled !== settled)
      this.publish({ ...now, refused, settled });
  }
}
