import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { LogSource, LogView, OpenLogs } from "./generated";
import { IpcError } from "./error";
import { LogsSession } from "./logs";
import {
  createFake,
  drivenFrames,
  logBatch,
  type FakeBackend,
} from "./testing";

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

const sent = (fake: FakeBackend) =>
  fake.calls
    .filter(({ command }) => command !== "logs_open")
    .map(({ command, request }) => [command, request]);

async function logging() {
  const fake = createFake();
  const session = new LogsSession(fake, drivenFrames().frames, OPEN);
  await vi.runAllTimersAsync();
  return { fake, session, stream: fake.stream("logs_open") };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

test("what changes before the id arrives goes once it does, and only what changed", async () => {
  const fake = createFake();
  const open = fake.hold("logs_open");
  const session = new LogsSession(fake, drivenFrames().frames, OPEN);
  const view = { ...VIEW, search: "refused" };
  session.setView(view);
  session.setWindow({ type: "tail", count: 60 });
  expect(sent(fake)).toEqual([]);
  open.release(4);
  await vi.runAllTimersAsync();
  expect(sent(fake)).toEqual([
    ["logs_set_view", { id: 4, view }],
    ["logs_set_window", { id: 4, window: { type: "tail", count: 60 } }],
  ]);
  session.setWindow({ type: "tail", count: 60 });
  session.setSource({ ...SOURCE, previous: true });
  expect(sent(fake).slice(2)).toEqual([
    ["logs_set_source", { id: 4, source: { ...SOURCE, previous: true } }],
  ]);
});

test("a batch keeps what it does not carry", async () => {
  const { session, stream } = await logging();
  const pods = [
    {
      name: "api-1",
      generated: null,
      status: "Running",
      tone: "neutral" as const,
      containers: [],
    },
  ];
  stream.push(logBatch({ pods, total: 3 }));
  stream.push(logBatch({ total: 4, dropped: 1 }));
  expect(session.getSnapshot()).toMatchObject({
    pods,
    total: 4,
    dropped: 1,
  });
});

test("a refused view stays refused through later batches until a view is taken", async () => {
  const fake = createFake();
  fake.refuse(
    "logs_set_view",
    "filter.invalid-regex",
    "the filter /(/ is no regex",
  );
  const session = new LogsSession(fake, drivenFrames().frames, OPEN);
  await vi.runAllTimersAsync();
  const stream = fake.stream("logs_open");
  session.setView({ ...VIEW, filter: "/(/" });
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().refused?.message).toBe(
    "the filter /(/ is no regex",
  );
  stream.push(logBatch());
  expect(session.getSnapshot().refused?.message).toBe(
    "the filter /(/ is no regex",
  );
  fake.reply("logs_set_view", null);
  session.setView({ ...VIEW, filter: "refused" });
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().refused).toBeUndefined();
});

test("a batch's arrived and changes come as Rust counts them, the old view's included", async () => {
  const { session, stream } = await logging();
  stream.push(logBatch({ arrived: 12_000 }));
  session.setView({ ...VIEW, filter: "error" });
  stream.push(logBatch({ arrived: 12_004 }));
  expect(session.getSnapshot()).toMatchObject({
    arrived: 12_004,
    changes: 0,
    settled: false,
  });
  stream.push(logBatch({ arrived: 3, changes: 1 }));
  expect(session.getSnapshot()).toMatchObject({
    arrived: 3,
    changes: 1,
    settled: true,
  });
});

test("a change sent is not settled until a batch counts it or Rust refuses it", async () => {
  const fake = createFake();
  fake.reply("logs_set_view", ({ view }) => {
    if (view.filter === "/(/") {
      throw new IpcError("filter.invalid-regex", "the filter /(/ is no regex");
    }
    return null;
  });
  const session = new LogsSession(fake, drivenFrames().frames, OPEN);
  await vi.runAllTimersAsync();
  const stream = fake.stream("logs_open");
  expect(session.getSnapshot().settled).toBe(true);
  session.setView({ ...VIEW, search: "refused" });
  expect(session.getSnapshot().settled).toBe(false);
  stream.push(logBatch());
  expect(session.getSnapshot().settled).toBe(false);
  stream.push(logBatch({ changes: 1 }));
  expect(session.getSnapshot().settled).toBe(true);
  session.setView({ ...VIEW, filter: "/(/" });
  expect(session.getSnapshot().settled).toBe(false);
  await vi.runAllTimersAsync();
  expect(session.getSnapshot().settled).toBe(true);
});
