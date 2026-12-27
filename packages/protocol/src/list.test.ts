import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError } from "./error";
import type { Item, ListQuery, RowGroup, Workload } from "./generated";
import { ListView, listQuery, READS_NOTHING } from "./list";
import {
  createFake,
  drivenFrames,
  listBatch,
  row,
  rowRun,
  type FakeBackend,
  type Pushed,
} from "./testing";

const QUERY = listQuery({
  space: "s",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaced: true,
});

const batch = (rest: Partial<Pushed<"list_subscribe">> = {}) =>
  listBatch({ total: 2, ...rest });

const sent = (fake: FakeBackend) =>
  fake.calls
    .filter(({ command }) => command !== "list_subscribe")
    .map(({ command, request }) => [command, request]);

async function listing() {
  const fake = createFake();
  const list = new ListView(fake, drivenFrames().frames, QUERY);
  await vi.runAllTimersAsync();
  return { fake, list, stream: fake.stream("list_subscribe") };
}

test("a query names what it sets, and the rest is none", () => {
  const { gvr } = QUERY;
  expect(listQuery({ space: "s", gvr, namespaced: false })).toEqual({
    space: "s",
    gvr,
    namespaced: false,
    namespaces: [],
    labelSelector: null,
    fieldSelector: null,
    owners: null,
    text: null,
    nameOnly: false,
    columns: null,
    sort: null,
    countBy: null,
    groupBy: null,
    values: null,
    annotated: false,
  });
  expect(
    listQuery({
      ...QUERY,
      namespaces: ["a", "b"],
      owners: ["uid"],
      text: undefined,
      nameOnly: true,
      countBy: "Status",
      sort: { column: "Name", descending: true },
    }),
  ).toEqual({
    ...QUERY,
    namespaces: ["a", "b"],
    owners: ["uid"],
    nameOnly: true,
    countBy: "Status",
    sort: { column: "Name", descending: true },
  });
});

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

test("a batch replaces the window and reports the cells it changed", async () => {
  const { list, stream } = await listing();

  stream.push(
    batch({
      columns: [{ name: "Name", kind: "string", priority: 0 }],
      window: { start: 4, items: ["a", "b"] },
      upserts: [row("a", ["a", 1]), row("b", ["b", 1])],
    }),
  );
  stream.push(batch({ upserts: [row("b", ["b", 2])] }));

  const snapshot = list.getSnapshot();
  expect(snapshot.start).toBe(4);
  expect(snapshot.items).toEqual(["a", "b"]);
  expect(snapshot.columns.map((c) => c.name)).toEqual(["Name"]);
  expect(snapshot.rows.get("b")?.cells).toEqual(["b", 2]);
  expect([...snapshot.changed]).toEqual([["b", [1]]]);

  stream.push(batch({ window: { start: 5, items: ["b"] } }));
  expect([...list.getSnapshot().rows.keys()]).toEqual(["b"]);
  expect(list.getSnapshot().changed.size).toBe(0);
});

test("the rows a batch does not upsert are the objects they were, so a grid draws only the ones that changed", async () => {
  const { list, stream } = await listing();

  stream.push(
    batch({
      columns: [{ name: "Name", kind: "string", priority: 0 }],
      window: { start: 0, items: ["a", "b"] },
      upserts: [row("a", ["a", 1]), row("b", ["b", 1])],
    }),
  );
  const before = list.getSnapshot().rows;

  stream.push(batch({ upserts: [row("b", ["b", 2])] }));
  const after = list.getSnapshot().rows;
  expect(after.get("a")).toBe(before.get("a"));
  expect(after.get("b")).not.toBe(before.get("b"));

  stream.push(
    batch({
      window: { start: 1, items: ["b", "c"] },
      upserts: [row("c", ["c", 1])],
    }),
  );
  expect(list.getSnapshot().rows.get("b")).toBe(after.get("b"));
});

test("a batch without counts keeps the previous ones", async () => {
  const { list, stream } = await listing();
  const counts = [{ value: "Running", count: 2 }];
  stream.push(batch({ window: { start: 0, items: [] }, counts }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().total).toBe(3);
  expect(list.getSnapshot().counts).toEqual(counts);
});

const workload = (ready: string): Workload => ({
  row: row("Deployment.apps/payments/api", ["api", ready]),
  object: null,
});

const group = (ready: string, rest: Partial<RowGroup> = {}): RowGroup => ({
  id: "Deployment.apps/payments/api",
  rows: 2,
  counts: [],
  workload: workload(ready),
  ...rest,
});

test("the window keeps the rows and groups its items name, and a group that a batch leaves alone", async () => {
  const { list, stream } = await listing();
  const items: Item[] = [
    { caption: "failing" },
    { group: "Deployment.apps/payments/api", open: true },
    "a",
    "b",
  ];
  stream.push(
    batch({
      window: { start: 0, items },
      upserts: [row("a", ["a", 1]), row("b", ["b", 1])],
      groups: [group("0/2")],
    }),
  );
  expect(list.getSnapshot().groups.get(group("0/2").id)).toEqual(group("0/2"));
  stream.push(batch({ upserts: [] }));
  expect([...list.getSnapshot().groups.keys()]).toHaveLength(1);
  expect([...list.getSnapshot().rows.keys()]).toEqual(["a", "b"]);

  stream.push(batch({ window: { start: 2, items: ["b"] } }));
  expect([...list.getSnapshot().rows.keys()]).toEqual(["b"]);
  expect(list.getSnapshot().groups.size).toBe(0);
});

test("a batch keeps the map of rows or of groups it brings nothing for, so nothing is worked out from it again", async () => {
  const { list, stream } = await listing();
  const items: Item[] = [{ group: group("0/2").id, open: true }, "a"];
  stream.push(
    batch({
      window: { start: 0, items },
      upserts: [row("a", ["a", 1])],
      groups: [group("0/2")],
    }),
  );
  const { rows, groups } = list.getSnapshot();

  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().rows).toBe(rows);
  expect(list.getSnapshot().groups).toBe(groups);

  stream.push(batch({ upserts: [row("a", ["a", 2])] }));
  expect(list.getSnapshot().rows).not.toBe(rows);
  expect(list.getSnapshot().groups).toBe(groups);

  const moved = list.getSnapshot().rows;
  stream.push(batch({ groups: [group("1/2")] }));
  expect(list.getSnapshot().rows).toBe(moved);
  expect(list.getSnapshot().groups).not.toBe(groups);
});

test("a workload's row reports the cells it changed, by its group's id", async () => {
  const { list, stream } = await listing();
  const { id } = group("0/2");
  stream.push(
    batch({
      window: { start: 0, items: [{ group: id, open: false }] },
      groups: [group("0/2")],
    }),
  );
  expect(list.getSnapshot().changedGroups.size).toBe(0);
  stream.push(batch({ groups: [group("1/2")] }));
  expect([...list.getSnapshot().changedGroups]).toEqual([[id, [1]]]);
  expect(list.getSnapshot().changed.size).toBe(0);
});

test("a batch without runs or largest keeps the previous ones", async () => {
  const { list, stream } = await listing();
  const runs = [rowRun(2)];
  const largest = { cpu: 4, memory: 8 };
  stream.push(batch({ window: { start: 0, items: [] }, runs, largest }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().runs).toEqual(runs);
  expect(list.getSnapshot().largest).toEqual(largest);
  stream.push(batch({ runs: [] }));
  expect(list.getSnapshot().runs).toEqual([]);
});

test("a batch without joined keeps what the list said of reading its pods, until another says", async () => {
  const { list, stream } = await listing();
  expect(list.getSnapshot().joined).toBeNull();
  stream.push(batch({ joined: { state: "pastShare" } }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().joined).toEqual({ state: "pastShare" });
  stream.push(batch({ joined: { state: "read" } }));
  expect(list.getSnapshot().joined).toEqual({ state: "read" });
});

test("a batch without health_unread keeps what the list said of the rows it could not tell, until another says", async () => {
  const { list, stream } = await listing();
  expect(list.getSnapshot().healthUnread).toBeNull();
  const unread = (rows: number) => ({
    rows,
    extension: "Cluster API",
    message: "no such key: phase",
  });
  stream.push(batch({ health_unread: unread(3) }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().healthUnread).toEqual(unread(3));
  stream.push(batch({ health_unread: unread(0) }));
  expect(list.getSnapshot().healthUnread).toEqual(unread(0));
});

test("a batch without parts keeps the previous ones, and a failed list has none", async () => {
  const { list, stream } = await listing();
  const parts = {
    count: 3,
    omitted: 0,
    unready: [
      {
        part: { kind: "namespace" as const, name: "team-b" },
        state: { state: "queued" as const },
        shown: false,
      },
    ],
  };
  stream.push(batch({ window: { start: 0, items: [] }, parts }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().parts).toEqual(parts);
  stream.push(batch({ parts: { count: 3, unready: [], omitted: 0 } }));
  expect(list.getSnapshot().parts.unready).toEqual([]);

  stream.push(batch({ parts }));
  stream.push(batch({ metrics: "absent" }));
  expect(list.getSnapshot().status.state).toBe("error");
  expect(list.getSnapshot().parts).toEqual({
    count: 1,
    unready: [],
    omitted: 0,
  });
});

test("a window says whether the list reads its metrics and is seen, and a change of that alone sends the window again", async () => {
  const fake = createFake();
  const list = new ListView(fake, drivenFrames().frames, QUERY);
  list.setReads({ metrics: true, seen: true });
  list.setWindow(0, 40);
  await vi.runAllTimersAsync();
  list.setReads({ metrics: true, seen: true });
  list.setReads({ metrics: false, seen: true });
  list.setReads({ metrics: false, seen: false });
  list.setWindow(0, 40);
  list.setWindow(10, 50);
  const said = (start: number, metrics: boolean, seen: boolean) => [
    "list_set_window",
    { id: 1, start, end: start + 40, metrics, seen },
  ];
  expect(sent(fake)).toEqual([
    said(0, true, true),
    said(0, false, true),
    said(0, false, false),
    said(10, false, false),
  ]);
  expect(fake.streams("list_subscribe")).toHaveLength(1);
});

test("metrics asked for before any window wait for it", async () => {
  const { fake, list } = await listing();
  list.setReads({ metrics: true, seen: true });
  expect(sent(fake)).toEqual([]);
  list.setWindow(0, 40);
  expect(sent(fake)).toEqual([
    [
      "list_set_window",
      { id: 1, start: 0, end: 40, metrics: true, seen: true },
    ],
  ]);
});

test("a batch's metrics state stays until another comes", async () => {
  const { list, stream } = await listing();
  expect(list.getSnapshot().metrics).toBeNull();
  stream.push(batch({ metrics: "ready" }));
  stream.push(batch({ total: 3 }));
  expect(list.getSnapshot().metrics).toBe("ready");
  stream.push(batch({ metrics: "unavailable" }));
  expect(list.getSnapshot().metrics).toBe("unavailable");
});

test("a batch that tells a list that metrics are absent fails the view, since Rust never does", async () => {
  const { list, stream } = await listing();
  stream.push(batch({ metrics: "ready" }));
  stream.push(batch({ metrics: "absent" }));
  const { status, metrics } = list.getSnapshot();
  expect(status.state === "error" && status.error.kind).toBe("internal");
  expect(metrics).toBe("ready");
});

const view = (text: string | null, sort: ListQuery["sort"] = null) => ({
  text,
  columns: null,
  sort,
  countBy: null,
  groupBy: null,
  values: null,
});

test("a view change is numbered and sent once the id is known, before the window, and the same view again sends nothing", async () => {
  const fake = createFake();
  const open = fake.hold("list_subscribe");
  const list = new ListView(fake, drivenFrames().frames, QUERY);
  list.setWindow(0, 40);
  list.setView(view("a"));
  list.setView(view("ab"));
  list.setView(view("ab"));
  expect(sent(fake)).toEqual([]);
  open.release(7);
  await vi.runAllTimersAsync();
  expect(sent(fake)).toEqual([
    ["list_set_view", { id: 7, view: 2, ...view("ab") }],
    ["list_set_window", { id: 7, start: 0, end: 40, ...READS_NOTHING }],
  ]);
  list.setView(view("ab", { column: "Name", descending: true }));
  list.setView(view("ab", { column: "Name", descending: true }));
  expect(sent(fake).slice(2)).toEqual([
    [
      "list_set_view",
      { id: 7, view: 3, ...view("ab", { column: "Name", descending: true }) },
    ],
  ]);
});

test("the query the rows answer is the one of the view the latest batch names, and older ones are forgotten", async () => {
  const { list, stream } = await listing();
  list.setView(view("a"));
  list.setView(view("ab"));
  list.setView(view("abc"));
  await vi.runAllTimersAsync();
  stream.push(batch({ view: 0 }));
  expect(list.queryOf(list.getSnapshot().view)).toEqual(QUERY);
  stream.push(batch({ view: 1 }));
  expect(list.queryOf(list.getSnapshot().view)).toEqual({
    ...QUERY,
    ...view("a"),
  });
  stream.push(batch());
  expect(list.queryOf(list.getSnapshot().view)).toEqual({
    ...QUERY,
    ...view("abc"),
  });
  expect(list.queryOf(1)).toBeUndefined();
  expect(list.queryOf(2)).toBeUndefined();
});

test("a text Rust refuses is said with the one the rows answer, the list as it was; any other refusal is the list's, and one of an older view is ignored", async () => {
  const fake = createFake();
  const refusing = new Set(["/(/"]);
  fake.reply("list_set_view", ({ text }) => {
    if (text && refusing.has(text)) {
      throw new IpcError("filter.invalid-regex", "no regex");
    }
    if (text === "gone") {
      throw new IpcError("subscription.not-found", "no list");
    }
    return null;
  });
  const list = new ListView(fake, drivenFrames().frames, QUERY);
  await vi.runAllTimersAsync();
  const stream = fake.stream("list_subscribe");
  stream.push(batch());
  list.setView(view("/(/"));
  await vi.runAllTimersAsync();
  const refused = {
    text: "/(/",
    kept: "",
    error: { code: "filter.invalid-regex" },
  };
  expect(list.getSnapshot()).toMatchObject({
    status: { state: "ready" },
    textRefused: refused,
  });
  stream.push(batch());
  expect(list.getSnapshot().textRefused).toMatchObject(refused);
  list.setView(view("a"));
  stream.push(batch());
  expect(list.getSnapshot().textRefused).toBeNull();

  refusing.add("b");
  list.setView(view("b"));
  list.setView(view("c"));
  await vi.runAllTimersAsync();
  stream.push(batch({ view: 4 }));
  expect(list.getSnapshot().textRefused).toBeNull();
  list.setView(view("gone"));
  await vi.runAllTimersAsync();
  expect(list.getSnapshot().status).toMatchObject({ state: "error" });
});
