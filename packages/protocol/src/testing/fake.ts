import { onTestFinished } from "vitest";
import type {
  Backend,
  CommandName,
  MessageOf,
  PlainCommand,
  RequestOf,
  ResponseOf,
  SubscriptionCommand,
} from "../backend";
import { IpcError } from "../error";
import type {
  Blocked,
  Context,
  ErrorCode,
  OperationEvent,
  Plan,
  PlanRequest,
  ServerStatus,
} from "../generated";
import { Channel, type Kept, type Opened } from "./channel";
import {
  DEFAULT_CONTEXT,
  ID_OPENS,
  PLUMBING,
  startup,
  type Replies,
} from "./defaults";

/** What a command answers: a value, or a promise of it. */
export type Answer<C extends CommandName> =
  ResponseOf<C> | Promise<ResponseOf<C>>;

/**
 * How the fake answers a command: with a value, with a promise the test
 * holds, or with a function of the request, which is given the stream it
 * opens when the command opens one and may throw to refuse.
 */
export type Reply<C extends CommandName> =
  | Answer<C>
  | (C extends SubscriptionCommand
      ? (request: RequestOf<C>, stream: Opened<C>) => Answer<C>
      : (request: RequestOf<C>) => Answer<C>);

/** What an action the test scripted ends in: the events its channel sends, or a refusal of the run. */
export type Outcome =
  | readonly OperationEvent[]
  | { readonly refuse: ErrorCode; readonly message?: string };

interface Action {
  readonly plan: Plan;
  readonly outcome: Outcome;
  readonly when: (request: PlanRequest) => boolean;
}

export interface Call {
  readonly command: CommandName;
  readonly request: unknown;
}

const NEVER = new Promise<never>(() => undefined);

const LISTS = ["list_subscribe", "helm_list_subscribe"] as const;

/** The opens whose streams an acknowledgement is of: a batch's `seq`, or a terminal's `bytes`. */
const ACKED = {
  list_ack: LISTS,
  object_ack: ["object_open"],
  helm_release_ack: ["helm_release_open"],
  logs_ack: ["logs_open"],
  shell_ack: ["shell_open"],
} as const satisfies Partial<
  Record<CommandName, readonly SubscriptionCommand[]>
>;
const NONE = Symbol("no reply");

function last<T>(items: readonly T[]): T | undefined {
  return items[items.length - 1];
}

/**
 * A backend for component tests that answers what a test scripts and
 * nothing else: a command the test did not script, and that has no default,
 * fails the test, naming it. It has no timers and no behaviour of the core:
 * its answers come through microtasks, so the test's fake timers and frames
 * drive everything, and what a stream says is what the test pushes.
 */
export class FakeBackend implements Backend {
  /** Every command the webview sent, in order, subscriptions included. */
  readonly calls: Call[] = [];
  readonly #replies = new Map<CommandName, unknown>();
  readonly #defaults: Replies;
  readonly #contexts: Context[] = [DEFAULT_CONTEXT];
  readonly #streams: Kept[] = [];
  readonly #unscripted = new Set<CommandName>();
  readonly #actions: Action[] = [];
  #ids = 0;
  #disposed = false;

  constructor() {
    this.#defaults = startup(() => this.#contexts);
  }

  /** Scripts a command's answer, in place of any it had. */
  reply<C extends CommandName>(command: C, reply: Reply<C>): void {
    this.#replies.set(command, reply);
  }

  /** Scripts a command to refuse with `code`, as Rust does. */
  refuse(
    command: CommandName,
    code: ErrorCode,
    message: string = code,
    rest: { blocked?: Blocked; server?: ServerStatus } = {},
  ): void {
    this.#replies.set(command, () => {
      throw new IpcError(code, message, rest.blocked, rest.server);
    });
  }

  /**
   * Adds contexts to the catalog the workbench starts with, each in a space
   * of its own name: a context of a name the catalog has replaces it.
   */
  contexts(...added: readonly Context[]): void {
    for (const next of added) {
      const at = this.#contexts.findIndex(({ name }) => name === next.name);
      if (at < 0) this.#contexts.push(next);
      else this.#contexts[at] = next;
    }
  }

  /**
   * Scripts a plan and what running it ends in, for the request `when`
   * accepts, any by default. The plan is what `command_plan` answers, and
   * `command_execute` of its id sends the events, or refuses.
   */
  action(
    plan: Plan,
    outcome: Outcome = [{ state: "done", text: "Done", undoUntil: null }],
    when: (request: PlanRequest) => boolean = () => true,
  ): void {
    if (this.#actions.length === 0) {
      this.reply("command_plan", (request) => this.#planned(request));
      this.reply("command_execute", (request, stream) =>
        this.#executed(request.plan, stream),
      );
    }
    this.#actions.push({ plan, outcome, when });
  }

  /** What the webview sent of a command, in order. */
  requests<C extends CommandName>(command: C): readonly RequestOf<C>[] {
    return this.calls
      .filter((call) => call.command === command)
      .map((call) => call.request as RequestOf<C>);
  }

  /** Every stream the webview opened with a command, in order. */
  streams<C extends SubscriptionCommand>(command: C): readonly Opened<C>[] {
    return this.#streams.filter(
      (stream) => stream.command === command,
    ) as unknown as readonly Opened<C>[];
  }

  /** The newest stream opened with a command, that `of` accepts if it is given; none is a failure of the test. */
  stream<C extends SubscriptionCommand>(
    command: C,
    of?: (request: RequestOf<C>) => boolean,
  ): Opened<C> {
    const found = last(
      this.streams(command).filter((stream) => of?.(stream.request) ?? true),
    );
    if (found === undefined) {
      throw new Error(`the webview opened no ${command}`);
    }
    return found;
  }

  invoke<C extends PlainCommand>(
    command: C,
    request: RequestOf<C>,
  ): Promise<ResponseOf<C>> {
    this.calls.push({ command, request });
    if (this.#disposed) return NEVER;
    this.#heard(command, request);
    return this.#answer(command, request, undefined) as Promise<ResponseOf<C>>;
  }

  subscribe<C extends SubscriptionCommand>(
    command: C,
    request: RequestOf<C>,
    onMessage: (message: MessageOf<C>) => void,
  ): Promise<ResponseOf<C>> {
    this.calls.push({ command, request });
    if (this.#disposed) return NEVER;
    const stream = new Channel(command, request, onMessage);
    this.#streams.push(stream);
    return this.#answer(command, request, stream).then((reply) => {
      stream.answered(reply);
      return reply as ResponseOf<C>;
    });
  }

  /** Stops answering, and fails the test that left a command unscripted. It runs when the test ends. */
  dispose(): void {
    this.#disposed = true;
    if (this.#unscripted.size > 0) {
      const names = [...this.#unscripted].join(", ");
      throw new Error(
        `the webview sent commands the test did not script: ${names}`,
      );
    }
  }

  #answer(
    command: CommandName,
    request: unknown,
    stream: Opened<SubscriptionCommand> | undefined,
  ): Promise<unknown> {
    const script = this.#script(command);
    if (script === NONE) {
      this.#unscripted.add(command);
      return Promise.reject(
        new Error(
          `no reply is scripted for ${command}: script it with reply() or refuse()`,
        ),
      );
    }
    try {
      return Promise.resolve(
        typeof script === "function"
          ? (script as (request: unknown, stream?: unknown) => unknown)(
              request,
              stream,
            )
          : script,
      );
    } catch (error) {
      return Promise.reject(
        error instanceof Error ? error : new Error(String(error)),
      );
    }
  }

  #script(command: CommandName): unknown {
    if (this.#replies.has(command)) return this.#replies.get(command);
    const given = this.#defaults[command];
    if (given !== undefined) return given;
    if ((ID_OPENS as readonly CommandName[]).includes(command)) {
      return () => ++this.#ids;
    }
    if ((PLUMBING as readonly CommandName[]).includes(command)) return null;
    return NONE;
  }

  #heard(command: CommandName, request: unknown): void {
    if (command === "list_set_view") {
      const { id, view } = request as RequestOf<"list_set_view">;
      this.#open(LISTS, id)?.viewed(view);
      return;
    }
    if (!(command in ACKED)) return;
    const { id, seq, bytes } = request as {
      id: number;
      seq?: number;
      bytes?: number;
    };
    this.#open(ACKED[command as keyof typeof ACKED], id)?.acked(
      seq ?? bytes ?? 0,
    );
  }

  #open(
    commands: readonly SubscriptionCommand[],
    id: number,
  ): Kept | undefined {
    return last(
      this.#streams.filter(
        (stream) => commands.includes(stream.command) && stream.id === id,
      ),
    );
  }

  #planned(request: PlanRequest): Plan {
    const action = this.#actions.find(({ when }) => when(request));
    if (action === undefined) {
      throw new Error(`no action is scripted for a ${request.action} plan`);
    }
    return action.plan;
  }

  #executed(id: number, stream: Opened<"command_execute">): null {
    const action = this.#actions.find(({ plan }) => plan.id === id);
    if (action === undefined) {
      throw new Error(`no action is scripted for plan ${String(id)}`);
    }
    const { outcome } = action;
    if ("refuse" in outcome) {
      throw new IpcError(outcome.refuse, outcome.message ?? outcome.refuse);
    }
    for (const event of outcome) stream.push(event);
    return null;
  }
}

/** A fake backend for the test running: it is disposed when the test ends, after its own hooks have run. */
export function createFake(): FakeBackend {
  const fake = new FakeBackend();
  onTestFinished(() => {
    fake.dispose();
  });
  return fake;
}
