import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  listQuery,
  type Backend,
  type ListBatch,
  type ListQuery,
  type RequestOf,
} from "@twigo/protocol";
import { createFrames } from "@twigo/protocol/testing";
import { useListView } from "./useListView";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const PODS = listQuery({
  space: "prod-eu",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaced: true,
});

function batch(metrics: ListBatch["metrics"], view = 0, seq = 1): ListBatch {
  return {
    seq,
    view,
    total: 0,
    columns: [{ name: "Name", kind: "string", priority: 0 }],
    window: { start: 0, items: [] },
    upserts: [],
    status: { state: "ready" },
    counts: null,
    groups: [],
    runs: null,
    largest: null,
    metrics,
  };
}

function fake() {
  const sends: ((batch: ListBatch) => void)[] = [];
  const invoked: [string, unknown][] = [];
  const opened: ((id: number) => void)[] = [];
  const backend: Backend = {
    invoke: (command, request) => {
      invoked.push([command, request]);
      return Promise.resolve(null as never);
    },
    subscribe: (_command, _request, onMessage) => {
      sends.push(onMessage);
      return deferred
        ? new Promise((resolve) => opened.push(resolve))
        : Promise.resolve(sends.length as never);
    },
  };
  let deferred = false;
  return {
    backend,
    views: () =>
      invoked.flatMap(([command, request]) =>
        command === "list_set_view"
          ? [request as RequestOf<"list_set_view">]
          : [],
      ),
    seen: () =>
      Object.fromEntries(
        invoked.flatMap(([command, request]) => {
          if (command !== "list_set_window") return [];
          const { id, seen } = request as RequestOf<"list_set_window">;
          return [[id, seen]];
        }),
      ),
    acks: () =>
      invoked.flatMap(([command, request]) =>
        command === "list_ack" ? [request as RequestOf<"list_ack">] : [],
      ),
    subscriptions: () => sends.length,
    defer: () => {
      deferred = true;
    },
    open: (id: number) => {
      opened.shift()?.(id);
    },
    send: (at: number, next: ListBatch) => {
      act(() => {
        sends[at]?.(next);
      });
    },
  };
}

async function shown(first: ListQuery) {
  const list = fake();
  const frames = createFrames();
  const view = renderHook(
    ({ query }) => useListView(list.backend, frames, query),
    {
      initialProps: { query: first },
    },
  );
  await act(() => vi.advanceTimersByTimeAsync(10));
  return {
    ...list,
    setReads: (reads: Parameters<typeof view.result.current.setReads>[0]) => {
      act(() => {
        view.result.current.setReads(reads);
      });
    },
    metrics: () => view.result.current.snapshot.metrics,
    shown: () => view.result.current.query,
    ask: async (query: ListQuery) => {
      view.rerender({ query });
      await act(() => vi.advanceTimersByTimeAsync(10));
    },
  };
}

test("a new subscription of the same list starts with the state the one it replaces last said, and the state of its own replaces it", async () => {
  const list = await shown(PODS);
  list.send(0, batch("forbidden"));
  expect(list.metrics()).toBe("forbidden");
  await list.ask({ ...PODS, namespaces: ["payments"] });
  list.send(1, batch(null));
  expect(list.metrics()).toBe("forbidden");
  await list.ask({ ...PODS, namespaces: ["auth"] });
  list.send(2, batch("ready"));
  expect(list.metrics()).toBe("ready");
});

test("a list that nobody sees any more says so of the subscription on screen too while its successor waits for a first batch", async () => {
  const list = await shown(PODS);
  list.send(0, batch(null));
  list.setReads({ metrics: true, seen: true });
  await list.ask({ ...PODS, namespaces: ["auth"] });
  expect(list.seen()).toEqual({ 1: true, 2: true });
  list.setReads({ metrics: false, seen: false });
  await act(() => vi.advanceTimersByTimeAsync(1000));
  expect(list.seen()).toEqual({ 1: false, 2: false });
});

test("a change of the view part is sent to the subscription the list has, and its query comes with the first batch that names it", async () => {
  const list = await shown(PODS);
  list.send(0, batch("forbidden"));
  expect(list.shown()).toEqual(PODS);
  await list.ask({ ...PODS, text: "payments" });
  expect(list.subscriptions()).toBe(1);
  expect(list.views()).toEqual([
    {
      id: 1,
      view: 1,
      text: "payments",
      columns: null,
      sort: null,
      countBy: null,
      groupBy: null,
      values: null,
    },
  ]);
  list.send(0, batch(null, 0, 2));
  expect(list.shown(), "the rows on screen answer the old query").toEqual(PODS);
  list.send(0, batch(null, 1, 3));
  expect(list.shown()).toEqual({ ...PODS, text: "payments" });
  expect(list.metrics(), "its state stays").toBe("forbidden");
});

test("changes of the view before the subscription has its id go out once, as the last", async () => {
  const list = fake();
  list.defer();
  const frames = createFrames();
  const view = renderHook(
    ({ query }) => useListView(list.backend, frames, query),
    {
      initialProps: { query: PODS },
    },
  );
  view.rerender({ query: { ...PODS, text: "a" } });
  view.rerender({ query: { ...PODS, text: "ab" } });
  await act(() => vi.advanceTimersByTimeAsync(10));
  expect(list.views()).toEqual([]);
  list.open(7);
  await act(() => vi.advanceTimersByTimeAsync(10));
  expect(list.views()).toMatchObject([{ id: 7, view: 2, text: "ab" }]);
  list.send(0, batch(null, 2));
  expect(view.result.current.query).toEqual({ ...PODS, text: "ab" });
});

test("a change of the namespaces and of the view together is one new subscription", async () => {
  const list = await shown(PODS);
  await list.ask({ ...PODS, namespaces: ["auth"], text: "web" });
  expect(list.subscriptions()).toBe(2);
  expect(list.views()).toEqual([]);
  list.send(1, batch(null));
  expect(list.shown()).toEqual({ ...PODS, namespaces: ["auth"], text: "web" });
});

test.each([
  ["resource", { ...PODS, gvr: { ...PODS.gvr, resource: "nodes" } }],
  ["space", { ...PODS, space: "staging" }],
])("a list of another %s starts with none", async (_, other) => {
  const list = await shown(PODS);
  list.send(0, batch("forbidden"));
  await list.ask(other);
  list.send(1, batch(null));
  expect(list.metrics()).toBeNull();
});

async function showing(first: ListQuery) {
  const list = fake();
  const frames = createFrames();
  const view = renderHook(
    ({ query, shown }) => useListView(list.backend, frames, query, shown),
    { initialProps: { query: first, shown: true } },
  );
  const settled = () => act(() => vi.advanceTimersByTimeAsync(100));
  await settled();
  return {
    ...list,
    settled,
    ask: async (query: ListQuery, shown: boolean) => {
      view.rerender({ query, shown });
      await settled();
    },
  };
}

test("a subscription made while the list does not show holds the ack of its first batch", async () => {
  const list = await showing(PODS);
  list.send(0, batch(null));
  await list.settled();
  expect(list.acks()).toEqual([{ id: 1, seq: 1 }]);

  await list.ask(PODS, false);
  await list.ask({ ...PODS, namespaces: ["auth"] }, false);
  list.send(1, batch(null));
  await list.settled();
  expect(list.acks()).toEqual([{ id: 1, seq: 1 }]);

  await list.ask({ ...PODS, namespaces: ["auth"] }, true);
  expect(list.acks()).toEqual([
    { id: 1, seq: 1 },
    { id: 2, seq: 1 },
  ]);
});

test("the subscription on screen holds its acks too while its successor waits for a first batch", async () => {
  const list = await showing(PODS);
  list.send(0, batch(null));
  await list.settled();
  await list.ask({ ...PODS, namespaces: ["auth"] }, true);
  await list.ask({ ...PODS, namespaces: ["auth"] }, false);
  list.send(0, batch(null, 0, 2));
  await list.settled();
  expect(list.acks()).toEqual([{ id: 1, seq: 1 }]);

  await list.ask({ ...PODS, namespaces: ["auth"] }, true);
  expect(list.acks()).toEqual([
    { id: 1, seq: 1 },
    { id: 1, seq: 2 },
  ]);
});

test("a subscription made while the list shows holds the ack of its first batch once the list hides before it comes", async () => {
  const list = await showing(PODS);
  list.send(0, batch(null));
  await list.settled();
  await list.ask({ ...PODS, namespaces: ["auth"] }, true);
  await list.ask({ ...PODS, namespaces: ["auth"] }, false);
  list.send(1, batch(null));
  await list.settled();
  expect(list.acks()).toEqual([{ id: 1, seq: 1 }]);

  await list.ask({ ...PODS, namespaces: ["auth"] }, true);
  expect(list.acks()).toEqual([
    { id: 1, seq: 1 },
    { id: 2, seq: 1 },
  ]);
});
