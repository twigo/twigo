import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Backend } from "./backend";
import type {
  LogBatch,
  LogSource,
  LogView,
  OpenLogs,
  SetLogView,
} from "./generated";
import { IpcError } from "./error";
import { LogsSession } from "./logs";
import { createFrames, createMockBackend, drivenFrames } from "./mock/testing";

const SOURCE: LogSource = {
  containers: { type: "default" },
  pods: null,
  since: { type: "seconds", seconds: 900 },
  previous: false,
};

const VIEW: LogView = { level: "all", filter: null, search: null, range: null };

const OPEN: OpenLogs = {
  target: {
    space: "s",
    gvr: { group: "apps", version: "v1", resource: "deployments" },
    namespace: "payments",
    name: "api",
  },
  source: SOURCE,
  view: VIEW,
};

function batch(seq: number, rest: Partial<LogBatch> = {}): LogBatch {
  return {
    seq,
    status: { state: "ready" },
    pods: null,
    total: 0,
    window: null,
    matches: null,
    histogram: null,
    dropped: 0,
    arrived: 0,
    changes: 0,
    ...rest,
  };
}

function fakeBackend() {
  let send: ((batch: LogBatch) => void) | undefined;
  let resolve: ((id: number) => void) | undefined;
  const calls: [string, unknown][] = [];
  const driven = drivenFrames();
  const backend: Backend = {
    invoke(command, request) {
      calls.push([command, request]);
      return Promise.resolve(null);
    },
    subscribe(_command, request, onMessage) {
      calls.push(["logs_open", request]);
      send = onMessage;
      return new Promise((res) => {
        resolve = res;
      });
    },
  };
  return {
    backend,
    calls,
    frames: driven.frames,
    draw: driven.draw,
    send: (b: LogBatch) => send?.(b),
    resolve: (id: number) => resolve?.(id),
  };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

test("what changes before the id arrives goes once it does, and only what changed", async () => {
  const fake = fakeBackend();
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  const view = { ...VIEW, search: "refused" };
  session.setView(view);
  session.setWindow({ type: "tail", count: 60 });
  expect(fake.calls.map(([command]) => command)).toEqual(["logs_open"]);
  fake.resolve(4);
  await vi.runAllTimersAsync();
  expect(fake.calls.slice(1)).toEqual([
    ["logs_set_view", { id: 4, view }],
    ["logs_set_window", { id: 4, window: { type: "tail", count: 60 } }],
  ]);
  session.setWindow({ type: "tail", count: 60 });
  session.setSource({ ...SOURCE, previous: true });
  expect(fake.calls.slice(3)).toEqual([
    ["logs_set_source", { id: 4, source: { ...SOURCE, previous: true } }],
  ]);
});

test("a batch keeps what it does not carry and is acked on the next frame", async () => {
  const fake = fakeBackend();
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  fake.resolve(2);
  await vi.runAllTimersAsync();
  const pods = [
    {
      name: "api-1",
      generated: null,
      status: "Running",
      tone: "neutral" as const,
      containers: [],
    },
  ];
  fake.send(batch(1, { pods, total: 3 }));
  fake.send(batch(2, { total: 4, dropped: 1 }));
  expect(session.getSnapshot()).toMatchObject({
    seq: 2,
    pods,
    total: 4,
    dropped: 1,
  });
  expect(fake.calls).not.toContainEqual(["logs_ack", { id: 2, seq: 2 }]);
  fake.draw();
  expect(fake.calls).toContainEqual(["logs_ack", { id: 2, seq: 2 }]);
});

test("a session closed before its id arrives closes once it does", async () => {
  const fake = fakeBackend();
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  session.close();
  fake.resolve(9);
  await vi.runAllTimersAsync();
  expect(fake.calls).toContainEqual(["logs_close", 9]);
});

test("a refused view stays refused through later batches until a view is taken", async () => {
  const fake = fakeBackend();
  const invoke = fake.backend.invoke.bind(fake.backend);
  let refuse = true;
  fake.backend.invoke = (command: string, request: unknown) => {
    if (command === "logs_set_view" && refuse)
      return Promise.reject(
        new IpcError("filter.invalid-regex", "the filter /(/ is no regex"),
      );
    return invoke(command as never, request as never);
  };
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  fake.resolve(5);
  await vi.runAllTimersAsync();
  session.setView({ ...VIEW, filter: "/(/" });
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().refused?.message).toBe(
    "the filter /(/ is no regex",
  );
  fake.send(batch(1));
  expect(session.getSnapshot().refused?.message).toBe(
    "the filter /(/ is no regex",
  );
  refuse = false;
  session.setView({ ...VIEW, filter: "refused" });
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().refused).toBeUndefined();
});

test("a batch's arrived and changes come as Rust counts them, the old view's included", async () => {
  const fake = fakeBackend();
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  fake.resolve(3);
  await vi.runAllTimersAsync();
  fake.send(batch(1, { arrived: 12_000 }));
  session.setView({ ...VIEW, filter: "error" });
  fake.send(batch(2, { arrived: 12_004 }));
  expect(session.getSnapshot()).toMatchObject({
    arrived: 12_004,
    changes: 0,
    settled: false,
  });
  fake.send(batch(3, { arrived: 3, changes: 1 }));
  expect(session.getSnapshot()).toMatchObject({
    arrived: 3,
    changes: 1,
    settled: true,
  });
});

test("a change sent is not settled until a batch counts it or Rust refuses it", async () => {
  const fake = fakeBackend();
  const invoke = fake.backend.invoke.bind(fake.backend);
  fake.backend.invoke = (command: string, request: unknown) => {
    if (
      command === "logs_set_view" &&
      (request as SetLogView).view.filter === "/(/"
    )
      return Promise.reject(
        new IpcError("filter.invalid-regex", "the filter /(/ is no regex"),
      );
    return invoke(command as never, request as never);
  };
  const session = new LogsSession(fake.backend, fake.frames, OPEN);
  fake.resolve(7);
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().settled).toBe(true);
  session.setView({ ...VIEW, search: "refused" });
  expect(session.getSnapshot().settled).toBe(false);
  fake.send(batch(1));
  expect(session.getSnapshot().settled).toBe(false);
  fake.send(batch(2, { changes: 1 }));
  expect(session.getSnapshot().settled).toBe(true);
  session.setView({ ...VIEW, filter: "/(/" });
  expect(session.getSnapshot().settled).toBe(false);
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().settled).toBe(true);
});

test("a mock's session is acknowledged through its frames, and needs no requestAnimationFrame", async () => {
  vi.stubGlobal("requestAnimationFrame", undefined);
  const backend = createMockBackend();
  const invoke = vi.spyOn(backend, "invoke");
  const session = new LogsSession(backend, createFrames(), {
    ...OPEN,
    target: { ...OPEN.target, space: "prod-eu" },
  });
  session.setWindow({ type: "tail", count: 60 });
  await vi.advanceTimersByTimeAsync(3000);
  expect(session.getSnapshot().seq).toBe(1);
  expect(invoke).toHaveBeenCalledWith("logs_ack", { id: 1, seq: 1 });
  session.close();
});
