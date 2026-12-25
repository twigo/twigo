import { afterEach, expect, test, vi } from "vitest";
import type { RequestOf } from "./backend";
import { IpcError } from "./error";
import type { Frames } from "./frames";
import type {
  ObjectBatch,
  OpenObject,
  SubscriptionId,
  ViewState,
} from "./generated";
import { Stream, type Ask, type StreamCalls } from "./stream";
import {
  createFake,
  drivenFrames,
  objectBatch,
  type FakeBackend,
} from "./testing";

interface Snapshot {
  readonly status: ViewState;
  readonly value: string;
}

class Probe extends Stream<ObjectBatch, Snapshot> {
  readonly window: Ask<number>;
  readonly carried: Ask<number>;
  readonly refusals: IpcError[] = [];
  readonly taken: string[] = [];

  constructor(
    calls: StreamCalls<ObjectBatch>,
    frames: Frames,
    fake: FakeBackend,
    refuse = false,
  ) {
    super(calls, frames, { status: { state: "connecting" }, value: "" });
    this.window = this.ask<number>({
      sent: undefined,
      same: (a, b) => a === b,
      send: (id, value) =>
        fake.invoke("list_set_window", {
          id,
          start: value,
          end: value,
          metrics: false,
          seen: false,
        }),
      ...(refuse && {
        refused: (error: IpcError) => {
          this.refusals.push(error);
        },
      }),
    });
    this.carried = this.ask<number>({
      sent: 5,
      same: (a, b) => a === b,
      send: (id, value) =>
        fake.invoke("logs_set_window", {
          id,
          window: { type: "tail", count: value },
        }),
    });
  }

  protected next(batch: ObjectBatch, previous: Snapshot): Snapshot {
    this.taken.push(batch.manifest ?? "");
    return {
      ...previous,
      status: { state: "ready" },
      value: batch.manifest ?? "",
    };
  }
}

const OPEN: OpenObject = {
  object: {
    space: "s",
    gvr: { group: "", version: "v1", resource: "pods" },
    namespaced: true,
    namespace: "payments",
    name: "api-0",
  },
  parts: {
    overview: true,
    manifest: false,
    events: false,
    related: false,
    usage: false,
    history: false,
  },
};

const told = (fake: FakeBackend) =>
  fake.calls.flatMap(({ command, request }) => {
    if (command === "object_ack") {
      const { id, seq } = request as RequestOf<"object_ack">;
      return [["ack", id, seq]];
    }
    if (command === "object_close") return [["close", request]];
    if (command === "list_set_window") {
      const { id, start } = request as RequestOf<"list_set_window">;
      return [["window", id, start]];
    }
    if (command === "logs_set_window") {
      const { id, window } = request as RequestOf<"logs_set_window">;
      return [["carried", id, window.type === "tail" ? window.count : 0]];
    }
    return [];
  });

function probing(refuse = false) {
  const fake = createFake();
  const driven = drivenFrames();
  const opening = fake.hold("object_open");
  const stream = new Probe(
    {
      open: (onBatch) => fake.subscribe("object_open", OPEN, onBatch),
      ack: (id, seq) => fake.invoke("object_ack", { id, seq }),
      close: (id) => fake.invoke("object_close", id),
      what: "probe",
    },
    driven.frames,
    fake,
    refuse,
  );
  const channel = fake.stream("object_open");
  return {
    stream,
    fake,
    draw: driven.draw,
    get calls() {
      return told(fake);
    },
    send: (seq: number, value = String(seq)) => {
      channel.push({ ...objectBatch({ manifest: value }), seq });
    },
    open: async (id: SubscriptionId) => {
      opening.release(id);
      await settled();
    },
    reject: async (code: IpcError["code"], message: string) => {
      opening.refuse(code, message);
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
  const fakeStream = probing();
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

test("a view that does not show applies its batch and holds the ack until it shows, whether it hid before the batch, after it or before the id", async () => {
  const before = probing();
  await before.open(7);
  before.stream.setShown(false);
  before.send(1);
  before.draw();
  expect(before.stream.getSnapshot().value).toBe("1");
  expect(before.calls).toEqual([]);
  before.stream.setShown(true);
  before.draw();
  before.draw();
  expect(before.calls).toEqual([["ack", 7, 1]]);

  const after = probing();
  await after.open(7);
  after.send(1);
  after.stream.setShown(false);
  after.draw();
  expect(after.calls).toEqual([]);
  after.stream.setShown(true);
  after.draw();
  expect(after.calls).toEqual([["ack", 7, 1]]);

  const early = probing();
  early.stream.setShown(false);
  early.send(1);
  await early.open(7);
  early.draw();
  expect(early.calls).toEqual([]);
  early.stream.setShown(true);
  early.draw();
  expect(early.calls).toEqual([["ack", 7, 1]]);
});

test("a view that shows again with nothing held acknowledges nothing", async () => {
  const fakeStream = probing();
  await fakeStream.open(7);
  fakeStream.send(1);
  fakeStream.draw();
  fakeStream.stream.setShown(false);
  fakeStream.stream.setShown(true);
  fakeStream.draw();
  expect(fakeStream.calls).toEqual([["ack", 7, 1]]);
});

test("a batch that comes before the id waits for it: the asks made meanwhile go out once, as the last of them, and then the ack", async () => {
  const fakeStream = probing();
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
  const back = probing();
  back.stream.carried.set(9);
  back.stream.carried.set(5);
  await back.open(1);
  expect(back.calls).toEqual([]);

  const changed = probing();
  changed.stream.carried.set(9);
  await changed.open(1);
  expect(changed.calls).toEqual([["carried", 1, 9]]);
});

test("the first batch is 1 and each next one is one more: a gap or a repeat fails the view and what comes after it is dropped", async () => {
  const gap = probing();
  await gap.open(7);
  gap.send(1);
  gap.send(3);
  expect(failure(gap.stream)?.code).toBe("internal.ipc");
  expect(failure(gap.stream)?.message).toContain("batch 3 where 2 was due");
  gap.send(2);
  gap.draw();
  expect(gap.stream.getSnapshot().value).toBe("1");
  expect(gap.calls).toEqual([["ack", 7, 1]]);

  const repeat = probing();
  await repeat.open(7);
  repeat.send(1);
  repeat.send(1);
  expect(failure(repeat.stream)?.message).toContain("batch 1 where 2 was due");

  const late = probing();
  await late.open(7);
  late.send(2);
  expect(failure(late.stream)?.message).toContain("batch 2 where 1 was due");
  expect(late.stream.getSnapshot().value).toBe("");
});

test("a view closed before its id comes closes the subscription once it does, and one closed after closes it at once", async () => {
  const before = probing();
  before.stream.close();
  expect(before.calls).toEqual([]);
  await before.open(4);
  expect(before.calls).toEqual([["close", 4]]);

  const after = probing();
  await after.open(5);
  after.stream.close();
  expect(after.calls).toEqual([["close", 5]]);
  await expect(after.stream.id()).rejects.toMatchObject({
    code: "subscription.not-found",
  });
});

test("a closed view takes no batch, sends no ask and acknowledges nothing, though a frame was asked for", async () => {
  const fakeStream = probing();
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
  const fakeStream = probing();
  const id = fakeStream.stream.id();
  await fakeStream.open(9);
  await expect(id).resolves.toBe(9);
});

test("a subscription that fails to open fails the view with why", async () => {
  const fakeStream = probing();
  await fakeStream.reject("server.forbidden", "no");
  expect(failure(fakeStream.stream)?.code).toBe("server.forbidden");
});

test("a view whose subscription failed to open hears no batch its channel sends after it, and publishes and acknowledges none", async () => {
  const fakeStream = probing();
  await fakeStream.reject("command.repeated", "sent twice");
  fakeStream.send(1);
  fakeStream.draw();
  expect(failure(fakeStream.stream)?.code).toBe("command.repeated");
  expect(fakeStream.stream.taken).toEqual([]);
  expect(fakeStream.calls).toEqual([]);
});

test("an ask that fails fails the view, unless its source takes the refusal", async () => {
  const failing = probing();
  failing.fake.refuse("list_set_window", "server.forbidden", "no");
  await failing.open(7);
  failing.send(1);
  failing.stream.window.set(10);
  await settled();
  expect(failure(failing.stream)?.code).toBe("server.forbidden");

  const refusing = probing(true);
  refusing.fake.refuse("list_set_window", "filter.invalid-regex", "no");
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
  const fakeStream = probing();
  fakeStream.fake.refuse("object_ack", "connect.other", "gone");
  await fakeStream.open(7);
  fakeStream.send(1);
  fakeStream.draw();
  await settled();
  expect(failure(fakeStream.stream)?.code).toBe("connect.other");
});
