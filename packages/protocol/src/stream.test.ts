import { afterEach, expect, test, vi } from "vitest";
import { IpcError } from "./error";
import type { Frames } from "./frames";
import type { SubscriptionId, ViewState } from "./generated";
import { drivenFrames } from "./mock/testing";
import { Stream, type Ask, type StreamCalls } from "./stream";

interface Batch {
  readonly seq: number;
  readonly value: string;
}

interface Snapshot {
  readonly status: ViewState;
  readonly value: string;
}

class Probe extends Stream<Batch, Snapshot> {
  readonly window: Ask<number>;
  readonly carried: Ask<number>;
  readonly refusals: IpcError[] = [];
  readonly taken: string[] = [];

  constructor(
    calls: StreamCalls<Batch>,
    frames: Frames,
    send: (kind: string, id: SubscriptionId, value: number) => Promise<unknown>,
    refuse = false,
  ) {
    super(calls, frames, { status: { state: "connecting" }, value: "" });
    this.window = this.ask<number>({
      sent: undefined,
      same: (a, b) => a === b,
      send: (id, value) => send("window", id, value),
      ...(refuse && {
        refused: (error: IpcError) => {
          this.refusals.push(error);
        },
      }),
    });
    this.carried = this.ask<number>({
      sent: 5,
      same: (a, b) => a === b,
      send: (id, value) => send("carried", id, value),
    });
  }

  protected next(batch: Batch, previous: Snapshot): Snapshot {
    this.taken.push(batch.value);
    return { ...previous, status: { state: "ready" }, value: batch.value };
  }
}

function fake(
  options: {
    ack?: (id: SubscriptionId, seq: number) => Promise<unknown>;
    window?: (id: SubscriptionId, window: number) => Promise<unknown>;
    refuse?: boolean;
  } = {},
) {
  const driven = drivenFrames();
  const calls: [string, ...unknown[]][] = [];
  let send: ((batch: Batch) => void) | undefined;
  let open: ((id: SubscriptionId) => void) | undefined;
  let fail: ((error: unknown) => void) | undefined;
  const streamCalls: StreamCalls<Batch> = {
    open: (onBatch) => {
      send = onBatch;
      return new Promise((resolve, reject) => {
        open = resolve;
        fail = reject;
      });
    },
    ack: (id, seq) => {
      calls.push(["ack", id, seq]);
      return options.ack?.(id, seq) ?? Promise.resolve(null);
    },
    close: (id) => {
      calls.push(["close", id]);
      return Promise.resolve(null);
    },
    what: "probe",
  };
  const stream = new Probe(
    streamCalls,
    driven.frames,
    (kind, id, value) => {
      calls.push([kind, id, value]);
      return kind === "window"
        ? (options.window?.(id, value) ?? Promise.resolve(null))
        : Promise.resolve(null);
    },
    options.refuse,
  );
  return {
    stream,
    calls,
    draw: driven.draw,
    send: (seq: number, value = String(seq)) => send?.({ seq, value }),
    open: async (id: SubscriptionId) => {
      open?.(id);
      await settled();
    },
    reject: async (error: unknown) => {
      fail?.(error);
      await settled();
    },
  };
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

function failure(stream: Probe) {
  const { status } = stream.getSnapshot();
  return status.state === "error" ? status.error : undefined;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

test("a batch is published at once and acknowledged on the next frame, never before it and once", async () => {
  vi.stubGlobal("requestAnimationFrame", undefined);
  const fakeStream = fake();
  await fakeStream.open(7);
  const heard = vi.fn();
  fakeStream.stream.subscribe(heard);

  fakeStream.send(1);
  expect(fakeStream.stream.getSnapshot().value).toBe("1");
  expect(heard).toHaveBeenCalledTimes(1);
  expect(fakeStream.calls).toEqual([]);

  fakeStream.draw();
  fakeStream.draw();
  expect(fakeStream.calls).toEqual([["ack", 7, 1]]);
});

test("a batch that comes before the id waits for it: the asks made meanwhile go out once, as the last of them, and then the ack", async () => {
  const fakeStream = fake();
  fakeStream.stream.window.set(10);
  fakeStream.stream.window.set(20);
  fakeStream.send(1);
  fakeStream.draw();
  expect(fakeStream.stream.getSnapshot().value).toBe("1");
  expect(fakeStream.calls).toEqual([]);

  await fakeStream.open(7);
  fakeStream.draw();
  expect(fakeStream.calls).toEqual([
    ["window", 7, 20],
    ["ack", 7, 1],
  ]);

  fakeStream.stream.window.set(20);
  fakeStream.stream.window.set(30);
  expect(fakeStream.calls.slice(2)).toEqual([["window", 7, 30]]);
});

test("an ask the open carried goes out once the id comes only if it changed meanwhile", async () => {
  const back = fake();
  back.stream.carried.set(9);
  back.stream.carried.set(5);
  await back.open(1);
  expect(back.calls).toEqual([]);

  const changed = fake();
  changed.stream.carried.set(9);
  await changed.open(1);
  expect(changed.calls).toEqual([["carried", 1, 9]]);
});

test("the first batch is 1 and each next one is one more: a gap or a repeat fails the view and what comes after it is dropped", async () => {
  const gap = fake();
  await gap.open(7);
  gap.send(1);
  gap.send(3);
  expect(failure(gap.stream)?.code).toBe("internal.ipc");
  expect(failure(gap.stream)?.message).toContain("batch 3 where 2 was due");
  gap.send(2);
  gap.draw();
  expect(gap.stream.getSnapshot().value).toBe("1");
  expect(gap.calls).toEqual([["ack", 7, 1]]);

  const repeat = fake();
  await repeat.open(7);
  repeat.send(1);
  repeat.send(1);
  expect(failure(repeat.stream)?.message).toContain("batch 1 where 2 was due");

  const late = fake();
  await late.open(7);
  late.send(2);
  expect(failure(late.stream)?.message).toContain("batch 2 where 1 was due");
  expect(late.stream.getSnapshot().value).toBe("");
});

test("a view closed before its id comes closes the subscription once it does, and one closed after closes it at once", async () => {
  const before = fake();
  before.stream.close();
  expect(before.calls).toEqual([]);
  await before.open(4);
  expect(before.calls).toEqual([["close", 4]]);

  const after = fake();
  await after.open(5);
  after.stream.close();
  expect(after.calls).toEqual([["close", 5]]);
  await expect(after.stream.id()).rejects.toMatchObject({
    code: "subscription.not-found",
  });
});

test("a closed view takes no batch, sends no ask and acknowledges nothing, though a frame was asked for", async () => {
  const fakeStream = fake();
  await fakeStream.open(7);
  fakeStream.send(1);
  fakeStream.stream.close();
  fakeStream.draw();
  fakeStream.send(2, "late");
  fakeStream.stream.window.set(5);
  expect(fakeStream.stream.taken).toEqual(["1"]);
  expect(fakeStream.stream.getSnapshot().value).toBe("1");
  expect(fakeStream.calls).toEqual([["close", 7]]);
});

test("the id is told once there is one, and commands that wait for it wait", async () => {
  const fakeStream = fake();
  const id = fakeStream.stream.id();
  await fakeStream.open(9);
  await expect(id).resolves.toBe(9);
});

test("a subscription that fails to open fails the view with why", async () => {
  const fakeStream = fake();
  await fakeStream.reject({
    code: "server.forbidden",
    kind: "forbidden",
    message: "no",
  });
  expect(failure(fakeStream.stream)?.code).toBe("server.forbidden");
});

test("an ask that fails fails the view, unless its source takes the refusal", async () => {
  const failing = fake({
    window: () => Promise.reject(new IpcError("server.forbidden", "no")),
  });
  await failing.open(7);
  failing.send(1);
  failing.stream.window.set(10);
  await settled();
  expect(failure(failing.stream)?.code).toBe("server.forbidden");

  const refusing = fake({
    window: () => Promise.reject(new IpcError("filter.invalid-regex", "no")),
    refuse: true,
  });
  await refusing.open(7);
  refusing.send(1);
  refusing.stream.window.set(10);
  await settled();
  expect(refusing.stream.getSnapshot().status).toEqual({ state: "ready" });
  expect(refusing.stream.refusals.map(({ code }) => code)).toEqual([
    "filter.invalid-regex",
  ]);
});

test("an acknowledgement that fails fails the view", async () => {
  const fakeStream = fake({
    ack: () => Promise.reject(new IpcError("connect.other", "gone")),
  });
  await fakeStream.open(7);
  fakeStream.send(1);
  fakeStream.draw();
  await settled();
  expect(failure(fakeStream.stream)?.code).toBe("connect.other");
});
