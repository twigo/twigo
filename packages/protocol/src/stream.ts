import { IpcError, toIpcError } from "./error";
import type { Frames } from "./frames";
import type { SubscriptionId, ViewState } from "./generated";

export interface StreamCalls<B> {
  /** Opens the subscription, whose batches may come before its id. */
  readonly open: (onBatch: (batch: B) => void) => Promise<SubscriptionId>;
  readonly ack: (id: SubscriptionId, seq: number) => Promise<unknown>;
  readonly close: (id: SubscriptionId) => Promise<unknown>;
  /** What it is, for the error its id gives once it is closed: `object`. */
  readonly what: string;
}

/** One thing a stream tells Rust again whenever it changes, such as a window. */
export interface AskOptions<T> {
  /** What the open already carried, if it carried it. */
  readonly sent: T | undefined;
  readonly same: (a: T, b: T) => boolean;
  readonly send: (id: SubscriptionId, value: T) => Promise<unknown>;
  /** What a refusal of the ask does; without it, a refusal fails the view. */
  readonly refused?: (error: IpcError, value: T) => void;
}

export interface Ask<T> {
  set(value: T): void;
}

/**
 * One subscription that streams batches, as a store for
 * `useSyncExternalStore` (ARCHITECTURE 4.3): what a list, a logs session, an
 * open object and an open release share, so that a source keeps only what is
 * its own. Rust numbers a stream's batches from 1 and sends one more only
 * once the last is acknowledged (ARCHITECTURE 3.5), so a batch that is not
 * the next fails the view: it missed something, and what it missed cannot be
 * asked for again. Each batch is published, then acknowledged on the next
 * frame, unless the view does not show: it then holds the batch, so Rust sends
 * nothing more and coalesces, and acknowledges it once the view shows.
 */
export abstract class Stream<
  B extends { readonly seq: number },
  S extends { readonly status: ViewState },
> {
  readonly #calls: StreamCalls<B>;
  readonly #frames: Frames;
  readonly #listeners = new Set<() => void>();
  #snapshot: S;
  #id: SubscriptionId | undefined;
  readonly #opened: Promise<SubscriptionId>;
  readonly #asks: (() => void)[] = [];
  #closed = false;
  #broken = false;
  #shown = true;
  #seq = 0;
  #unacked: number | undefined;

  protected constructor(calls: StreamCalls<B>, frames: Frames, initial: S) {
    this.#calls = calls;
    this.#frames = frames;
    this.#snapshot = initial;
    this.#opened = calls.open((batch) => {
      this.#take(batch);
    });
    this.#opened.then(
      (id) => {
        this.#id = id;
        if (this.#closed) {
          void calls.close(id);
          return;
        }
        for (const push of this.#asks) push();
        this.#ack();
      },
      (error: unknown) => {
        this.#broken = true;
        this.fail(error);
      },
    );
  }

  protected abstract next(batch: B, previous: S): S | IpcError;

  protected failed(error: IpcError, previous: S): S {
    return { ...previous, status: { state: "error", error } };
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  readonly getSnapshot = (): S => this.#snapshot;

  /** Its subscription's id, which commands name it by, once it is open: a batch may come before the id. */
  id(): Promise<SubscriptionId> {
    return this.#opened.then((id) => {
      if (this.#closed)
        throw new IpcError(
          "subscription.not-found",
          `the ${this.#calls.what} is closed`,
        );
      return id;
    });
  }

  setShown(shown: boolean): void {
    if (shown === this.#shown) return;
    this.#shown = shown;
    if (shown) this.#ack();
  }

  close(): void {
    this.#closed = true;
    this.#listeners.clear();
    if (this.#id !== undefined) void this.#calls.close(this.#id);
  }

  /**
   * An ask that changes, sent once the subscription has its id and whenever
   * its value differs from the one sent last, so that those made before the
   * id go out as the last of them.
   */
  protected ask<T>({ sent, same, send, refused }: AskOptions<T>): Ask<T> {
    let wanted = sent;
    let told = sent;
    const push = () => {
      const id = this.#id;
      if (id === undefined || wanted === undefined || this.#closed) return;
      if (told !== undefined && same(wanted, told)) return;
      const value = wanted;
      told = value;
      send(id, value).catch((error: unknown) => {
        if (refused) refused(toIpcError(error), value);
        else this.fail(error);
      });
    };
    this.#asks.push(push);
    return {
      set: (value) => {
        wanted = value;
        push();
      },
    };
  }

  protected publish(snapshot: S): void {
    if (this.#closed) return;
    this.#snapshot = snapshot;
    for (const listener of this.#listeners) listener();
  }

  protected fail(error: unknown): void {
    this.publish(this.failed(toIpcError(error), this.#snapshot));
  }

  #take(batch: B): void {
    if (this.#closed || this.#broken) return;
    const expected = this.#seq + 1;
    if (batch.seq !== expected) {
      this.#broken = true;
      this.fail(
        new IpcError(
          "internal.ipc",
          `the ${this.#calls.what} was sent batch ${String(batch.seq)} where ${String(expected)} was due`,
        ),
      );
      return;
    }
    this.#seq = batch.seq;
    const next = this.next(batch, this.#snapshot);
    if (next instanceof IpcError) {
      this.fail(next);
      return;
    }
    this.publish(next);
    this.#unacked = batch.seq;
    this.#ack();
  }

  #ack(): void {
    const seq = this.#unacked;
    if (seq === undefined || this.#id === undefined) return;
    this.#frames(() => {
      const id = this.#id;
      if (
        this.#closed ||
        id === undefined ||
        !this.#shown ||
        this.#unacked !== seq
      )
        return;
      this.#unacked = undefined;
      this.#calls.ack(id, seq).catch((error: unknown) => {
        this.fail(error);
      });
    });
  }
}
