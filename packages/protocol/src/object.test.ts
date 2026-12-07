import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  History,
  ObjectParts,
  ObjectQuery,
  Overview,
  Usage,
} from "./generated";
import { ObjectView } from "./object";
import { createFake, drivenFrames, objectBatch } from "./testing";

const POD: ObjectQuery = {
  space: "s",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaced: true,
  namespace: "payments",
  name: "api-0",
};

const OVERVIEW: ObjectParts = {
  overview: true,
  manifest: false,
  events: false,
  related: false,
  usage: false,
  history: false,
};

const DOCUMENT: Overview = {
  header: {
    owner: null,
    node: null,
    created: null,
    generated: null,
    printed: [],
    sentence: [],
    vitals: [],
  },
  sections: [
    {
      id: "core.metadata",
      title: "Metadata",
      summary: [],
      tone: null,
      fold: "open",
      blocks: [],
    },
  ],
};

async function viewing(ask: ObjectParts = OVERVIEW) {
  const fake = createFake();
  const view = new ObjectView(fake, drivenFrames().frames, POD, ask);
  await vi.runAllTimersAsync();
  return { fake, view, stream: fake.stream("object_open") };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

test("a batch keeps the parts it does not carry", async () => {
  const { view, stream } = await viewing();
  stream.push(objectBatch({ overview: DOCUMENT }));
  stream.push(objectBatch({ manifest: "{}" }));
  expect(view.getSnapshot().overview).toBe(DOCUMENT);
  expect(view.getSnapshot().manifest).toBe("{}");
});

const USAGE: Usage = {
  state: "ready",
  waiting: false,
  sampled: "2026-11-13T10:00:00Z",
  cpu: { used: 250_000_000, request: null, limit: null, allocatable: null },
  memory: {
    used: 64 * 1024 * 1024,
    request: null,
    limit: null,
    allocatable: null,
  },
  containers: [],
};

test("a batch's usage stays until another comes, and goes with a deleted object", async () => {
  const { view, stream } = await viewing({ ...OVERVIEW, usage: true });
  expect(view.getSnapshot().usage).toBeUndefined();
  stream.push(objectBatch({ overview: DOCUMENT, usage: USAGE }));
  stream.push(objectBatch({ manifest: "{}" }));
  expect(view.getSnapshot().usage).toBe(USAGE);
  const next = { ...USAGE, sampled: "2026-11-13T10:00:15Z" };
  stream.push(objectBatch({ usage: next }));
  expect(view.getSnapshot().usage).toBe(next);
  stream.push(objectBatch({ exists: false }));
  expect(view.getSnapshot().usage).toBeUndefined();
});

test("an absent usage withdraws the usage, as if none had come, until a later batch brings one", async () => {
  const { view, stream } = await viewing({ ...OVERVIEW, usage: true });
  stream.push(objectBatch({ overview: DOCUMENT, usage: USAGE }));
  expect(view.getSnapshot().usage).toBe(USAGE);
  stream.push(
    objectBatch({
      usage: {
        ...USAGE,
        state: "absent",
        sampled: null,
        cpu: { ...USAGE.cpu, used: null },
        memory: { ...USAGE.memory, used: null },
      },
    }),
  );
  expect(view.getSnapshot().usage).toBeUndefined();
  stream.push(objectBatch({ manifest: "{}" }));
  expect(view.getSnapshot().usage).toBeUndefined();
  stream.push(objectBatch({ usage: USAGE }));
  expect(view.getSnapshot().usage).toBe(USAGE);
});

test("showing the usage part asks for it, and asks again only when it changes", async () => {
  const { fake, view } = await viewing();
  view.setAsk({ ...OVERVIEW, usage: true });
  view.setAsk({ ...OVERVIEW, usage: true });
  view.setAsk(OVERVIEW);
  expect(fake.requests("object_set_parts")).toEqual([
    { id: 1, parts: { ...OVERVIEW, usage: true } },
    { id: 1, parts: OVERVIEW },
  ]);
});

const REVISIONS: History = {
  revisions: [
    {
      name: "ticker-6b9f7d5c84",
      uid: "2",
      number: 3,
      earlier: [1],
      created: "2026-12-07T10:00:00Z",
      images: ["ticker:1.2"],
      restart: false,
      cause: null,
      current: true,
      pods: { ready: 2, desired: 2 },
    },
  ],
  problem: null,
};

test("a batch's history stays until another comes, and asking for it is asking for a part", async () => {
  const { fake, view, stream } = await viewing();
  view.setAsk({ ...OVERVIEW, history: true });
  view.setAsk({ ...OVERVIEW, history: true });
  expect(fake.requests("object_set_parts")).toEqual([
    { id: 1, parts: { ...OVERVIEW, history: true } },
  ]);
  stream.push(objectBatch({ overview: DOCUMENT, history: REVISIONS }));
  stream.push(objectBatch({ manifest: "{}" }));
  expect(view.getSnapshot().history).toBe(REVISIONS);
  const next = { ...REVISIONS, revisions: [] };
  stream.push(objectBatch({ history: next }));
  expect(view.getSnapshot().history).toBe(next);
});

test("a deleted object drops its document", async () => {
  const { view, stream } = await viewing();
  stream.push(objectBatch({ overview: DOCUMENT }));
  stream.push(objectBatch({ exists: false }));
  expect(view.getSnapshot().exists).toBe(false);
  expect(view.getSnapshot().overview).toBeUndefined();
});

test("values asked for before the id comes are read once it does", async () => {
  const fake = createFake();
  const open = fake.hold("object_open");
  fake.reply("object_values", ["0644"]);
  const view = new ObjectView(fake, drivenFrames().frames, POD, OVERVIEW);
  const read = view.values(["mode"]);
  await vi.runAllTimersAsync();
  expect(fake.requests("object_values")).toEqual([]);
  open.release(5);
  await read;
  expect(fake.requests("object_values")).toEqual([{ id: 5, keys: ["mode"] }]);
});
