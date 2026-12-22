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
  Space,
} from "../generated";
import { Channel, type Kept, type Opened } from "./channel";
import {
  DEFAULT_CONTEXT,
  ID_OPENS,
  PLUMBING,
  startup,
  type Listed,
  type Replies,
} from "./defaults";

export type Answer<C extends CommandName> =
  ResponseOf<C> | Promise<ResponseOf<C>>;

/**
 * How the fake answers a command: with a value, with a promise the test
 * holds, or with a function of the request, which is given the stream it
 * opens when the command opens one and may throw an `IpcError` to refuse.
 */
export type Reply<C extends CommandName> =
  | Answer<C>
  | (C extends SubscriptionCommand
      ? (request: RequestOf<C>, stream: Opened<C>) => Answer<C>
      : (request: RequestOf<C>) => Answer<C>);

export type Outcome =
  | readonly OperationEvent[]
  | { readonly refuse: ErrorCode; readonly message?: string };

interface Action {
  readonly plan: Plan;
  readonly outcome: Outcome;
  readonly when: (request: PlanRequest) => boolean;
  next: number;
}

/** The calls of a command that wait for the test, which answers or fails them in the order they came. */
export interface Held<C extends CommandName> {
  release(answer: ResponseOf<C>): void;
  refuse(code: ErrorCode, message?: string): void;
}

export interface Call {
  readonly command: CommandName;
  readonly request: unknown;
}

const NEVER = new Promise<never>(() => undefined);

const LISTS = ["list_subscribe", "helm_list_subscribe"] as const;

/** The opens whose streams an acknowledgement is of: a batch's `seq`, or a terminal's `bytes`. */
const ACKED = {
  attention_ack: ["attention_open"],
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
 * fails the test, naming it. It has no timers, and of the core's behaviour
 * only that a space opened or closed joins or leaves its list: its answers
 * come through microtasks, so the test's fake timers and frames drive
 * everything, and what a stream says is what the test pushes.
 */
export class FakeBackend implements Backend {
  readonly calls: Call[] = [];
  readonly #replies = new Map<CommandName, unknown>();
  readonly #defaults: Replies;
  readonly #listed: Listed = { contexts: [DEFAULT_CONTEXT] };
  readonly #streams: Kept[] = [];
  readonly #unscripted = new Set<CommandName>();
  readonly #mistakes = new Set<string>();
  readonly #meant = new Set<Error>();
  readonly #actions: Action[] = [];
  readonly #planned = new Map<number, Action>();
  #ids = 0;
  #disposed = false;

  constructor() {
    this.#defaults = startup(this.#listed);
  }

  reply<C extends CommandName>(command: C, reply: Reply<C>): void {
    this.#replies.set(command, reply);
  }

  /** Scripts a command to wait: each call is answered by a `release` and failed by a `refuse`, the oldest first, and none is a failure of the test. */
  hold<C extends CommandName>(command: C): Held<C> {
    const waiting: {
      release: (answer: ResponseOf<C>) => void;
      fail: (error: IpcError) => void;
    }[] = [];
    this.#replies.set(
      command,
      () =>
        new Promise<ResponseOf<C>>((release, fail) => {
          waiting.push({ release, fail });
        }),
    );
    const oldest = () => {
      const next = waiting.shift();
      if (next === undefined) throw new Error(`no ${command} waits`);
      return next;
    };
    return {
      release: (answer) => {
        oldest().release(answer);
      },
      refuse: (code, message = code) => {
        oldest().fail(new IpcError(code, message));
      },
    };
  }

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
   * Scripts a command to fail with `reason`, which is not an `IpcError`, as
   * a call does that never reaches the core. A reply that throws anything
   * but an `IpcError` without this is a mistake of the test.
   */
  reject(command: CommandName, reason: Error): void {
    this.#meant.add(reason);
    this.#replies.set(command, () => {
      throw reason;
    });
  }

  /**
   * Adds contexts to the catalog the workbench starts with, each in a space
   * of its own name: a context of a name the catalog has replaces it. Every
   * watch of the catalog that is open is told, and it answers the catalog.
   */
  contexts(...added: readonly Context[]): readonly Context[] {
    const { contexts } = this.#listed;
    for (const next of added) {
      const at = contexts.findIndex(({ name }) => name === next.name);
      if (at < 0) contexts.push(next);
      else contexts[at] = next;
    }
    if (added.length > 0) {
      for (const watch of this.streams("contexts_watch")) {
        watch.push({ contexts: [...contexts], failures: [] });
      }
    }
    return contexts;
  }

  /** The spaces that are open, in place of one for each context. */
  spaces(...open: readonly Space[]): void {
    this.#listed.spaces = open;
  }

  /**
   * Scripts a plan and what running it ends in, for the request `when`
   * accepts, any by default. `command_plan` answers the plan under a new id
   * each time, from its own, and `command_execute` of an id it gave sends the
   * events, or refuses. The core never gives an id twice: ids of two actions
   * that meet fail the test.
   */
  action(
    plan: Plan,
    outcome: Outcome = [{ state: "done", text: "Done", undoUntil: null }],
    when: (request: PlanRequest) => boolean = () => true,
  ): void {
    if (this.#actions.length === 0) {
      this.reply("command_plan", (request) => this.#plan(request));
      this.reply("command_execute", (request, stream) =>
        this.#execute(request.plan, stream),
      );
    }
    this.#actions.push({ plan, outcome, when, next: plan.id });
  }

  requests<C extends CommandName>(command: C): readonly RequestOf<C>[] {
    return this.calls
      .filter((call) => call.command === command)
      .map((call) => call.request as RequestOf<C>);
  }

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
    return this.#answer(
      command,
      request,
      undefined,
      this.#taking(command, request),
    ) as Promise<ResponseOf<C>>;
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

  /** Stops answering, and fails the test that left a command unscripted or whose reply threw what is not an `IpcError`. It runs when the test ends. */
  dispose(): void {
    this.#disposed = true;
    const problems: string[] = [];
    if (this.#unscripted.size > 0) {
      const names = [...this.#unscripted].join(", ");
      problems.push(
        `the webview sent commands the test did not script: ${names}`,
      );
    }
    if (this.#mistakes.size > 0) {
      const found = [...this.#mistakes].join("; ");
      problems.push(
        `a reply of the test threw what is not an IpcError: ${found}`,
      );
    }
    if (problems.length > 0) throw new Error(problems.join("\n"));
  }

  #answer(
    command: CommandName,
    request: unknown,
    stream: Opened<SubscriptionCommand> | undefined,
    taken?: () => void,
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
      const answer =
        typeof script === "function"
          ? (script as (request: unknown, stream?: unknown) => unknown)(
              request,
              stream,
            )
          : script;
      if (!(answer instanceof Promise)) {
        taken?.();
        return Promise.resolve(answer);
      }
      return answer.then(
        (reply: unknown) => {
          taken?.();
          return reply;
        },
        (error: unknown) => {
          throw this.#judged(command, error);
        },
      );
    } catch (error) {
      return Promise.reject(this.#judged(command, error));
    }
  }

  /** What a command's request does once its reply has succeeded: a list takes the view it was asked for. */
  #taking(command: CommandName, request: unknown): (() => void) | undefined {
    if (command !== "list_set_view") return undefined;
    const { id, view } = request as RequestOf<"list_set_view">;
    const list = this.#open(LISTS, id);
    return () => {
      list?.viewed(view);
    };
  }

  #judged(command: CommandName, error: unknown): Error {
    const thrown = error instanceof Error ? error : new Error(String(error));
    if (!(thrown instanceof IpcError) && !this.#meant.has(thrown)) {
      this.#mistakes.add(`${command}: ${String(thrown)}`);
    }
    return thrown;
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

  #plan(request: PlanRequest): Plan {
    const action = this.#actions.find(({ when }) => when(request));
    if (action === undefined) {
      throw new Error(`no action is scripted for a ${request.action} plan`);
    }
    const id = action.next++;
    if (this.#planned.has(id)) {
      throw new Error(
        `plan ${String(id)} was made twice, by actions whose ids meet`,
      );
    }
    this.#planned.set(id, action);
    return { ...action.plan, id };
  }

  #execute(id: number, stream: Opened<"command_execute">): null {
    const action = this.#planned.get(id);
    if (action === undefined) {
      throw new Error(`no plan ${String(id)} was made`);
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
