import type {
  CommandName,
  MessageOf,
  RequestOf,
  SubscriptionCommand,
} from "../backend";
import type { ShellMessage } from "../generated";

/** The commands whose messages are numbered batches, each sent once the last is acknowledged. */
export const BATCH_COMMANDS = [
  "list_subscribe",
  "helm_list_subscribe",
  "object_open",
  "helm_release_open",
  "logs_open",
] as const satisfies readonly SubscriptionCommand[];

export type BatchCommand = (typeof BATCH_COMMANDS)[number];

const LIST_COMMANDS: readonly CommandName[] = [
  "list_subscribe",
  "helm_list_subscribe",
];

type Unnumbered<B> = B extends { view: number }
  ? Omit<B, "seq" | "view"> & { seq?: number; view?: number }
  : Omit<B, "seq"> & { seq?: number };

/**
 * What a test pushes down a channel: a batch without the `seq` the fake
 * numbers it by, and a list's without the `view` it echoes, unless the batch
 * names its own; a terminal's output as text, which the channel delivers as
 * the bytes it is; any other message as it is.
 */
export type Pushed<C extends SubscriptionCommand> = C extends BatchCommand
  ? Unnumbered<MessageOf<C>>
  : C extends "shell_open"
    ? ShellMessage | string
    : MessageOf<C>;

/**
 * A stream or a watch the webview opened, as the fake holds it: what asked
 * for it, and what a test says down its channel.
 */
export interface Opened<C extends SubscriptionCommand> {
  readonly command: C;
  readonly request: RequestOf<C>;
  /**
   * The id its commands name it by once its open has answered, a
   * terminal's from its request; none before, and none for a watch.
   */
  readonly id: number | undefined;
  /** What the webview acknowledged, in order: the `seq` of a batch, the bytes of a terminal's output. */
  readonly acks: readonly number[];
  /**
   * Sends one message down the channel as Rust does: a batch is numbered from
   * 1 and a list's carries the number of the last view it was asked for,
   * both unless the batch names its own. The reply of the open need not have
   * come.
   */
  push(message: Pushed<C>): void;
  /**
   * From now on keeps at most one batch unacknowledged as Rust does: a batch
   * pushed while one waits is held, the latest of those held replacing the
   * others, and goes out with the ack.
   */
  holdUnacked(): void;
  /** Ends the channel as Rust does when it drops it: a push after it is an error. */
  end(): void;
}

/** What the fake keeps of a stream, whatever opened it. */
export interface Kept {
  readonly command: SubscriptionCommand;
  readonly id: number | undefined;
  /** The open answered `reply`. */
  answered(reply: unknown): void;
  /** The webview asked for a view of its list. */
  viewed(view: number): void;
  /** The webview acknowledged a batch, or a terminal's bytes. */
  acked(value: number): void;
}

/** An `Opened` with what only the fake calls. */
export class Channel<C extends SubscriptionCommand> implements Opened<C>, Kept {
  readonly command: C;
  readonly request: RequestOf<C>;
  readonly acks: number[] = [];
  readonly #deliver: (message: MessageOf<C>) => void;
  #id: number | undefined;
  #seq = 0;
  #view = 0;
  #holding = false;
  #unacked: number | undefined;
  #held: Pushed<C> | undefined;
  #ended = false;

  constructor(
    command: C,
    request: RequestOf<C>,
    deliver: (message: MessageOf<C>) => void,
  ) {
    this.command = command;
    this.request = request;
    this.#deliver = deliver;
    if (command === "shell_open") this.#id = (request as { id: number }).id;
  }

  get id(): number | undefined {
    return this.#id;
  }

  answered(reply: unknown): void {
    if (typeof reply === "number") this.#id = reply;
  }

  viewed(view: number): void {
    this.#view = view;
  }

  acked(value: number): void {
    this.acks.push(value);
    if (this.#unacked !== value) return;
    this.#unacked = undefined;
    const held = this.#held;
    this.#held = undefined;
    if (held !== undefined) this.#send(held);
  }

  push(message: Pushed<C>): void {
    if (this.#ended) {
      throw new Error(`the channel of ${this.command} has ended`);
    }
    if (this.#holding && this.#unacked !== undefined) {
      this.#held = message;
      return;
    }
    this.#send(message);
  }

  holdUnacked(): void {
    this.#holding = true;
  }

  end(): void {
    this.#ended = true;
  }

  #send(message: Pushed<C>): void {
    if (this.command === "shell_open") {
      this.#deliver(
        (typeof message === "string"
          ? new TextEncoder().encode(message).buffer
          : message) as MessageOf<C>,
      );
      return;
    }
    if (!isBatch(this.command)) {
      this.#deliver(message as MessageOf<C>);
      return;
    }
    const batch = message as { seq?: number; view?: number };
    const seq = batch.seq ?? this.#seq + 1;
    this.#seq = seq;
    if (this.#holding) this.#unacked = seq;
    this.#deliver({
      ...batch,
      seq,
      ...(LIST_COMMANDS.includes(this.command) && {
        view: batch.view ?? this.#view,
      }),
    } as MessageOf<C>);
  }
}

function isBatch(command: CommandName): command is BatchCommand {
  return (BATCH_COMMANDS as readonly CommandName[]).includes(command);
}
