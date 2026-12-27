import { expect, test } from "vitest";
import {
  IpcError,
  type Gvr,
  type Parts,
  type PartState,
  type Resource,
  type ViewState,
} from "@twigo/protocol";
import { wire } from "@twigo/protocol/testing";
import { PODS } from "../kinds";
import type { ListStatus } from "./listStatus";
import { listNotes, rowsOf, unreadPods } from "./notes";

const CUSTOM = { group: "example.com", version: "v1", resource: "widgets" };

const list = (rest: Partial<ListStatus> = {}): ListStatus => ({
  title: "Pods",
  query: undefined,
  total: 3,
  status: { state: "ready" },
  parts: { count: 1, omitted: 0, unready: [] },
  columns: [],
  counts: [],
  joined: null,
  healthUnread: null,
  ...rest,
});

const says = (rest: Partial<ListStatus>, gvr: Gvr = PODS) =>
  listNotes(list(rest), gvr);

const refused = wire("connect.refused", "Connection refused (os error 61)");

test.each<[string, ViewState]>([
  ["is up to date", { state: "ready" }],
  ["lists again under its rows", { state: "relisting" }],
  ["connects, as its skeleton shows", { state: "connecting" }],
  [
    "cannot connect, as the line over its skeleton says",
    { state: "connecting", cause: refused },
  ],
  ["has loaded nothing yet", { state: "syncing", loaded: 0 }],
  ["lost the connection, as the cluster's card says", { state: "stale" }],
  [
    "is refused, as its body says",
    { state: "forbidden", verb: "list", resource: "pods" },
  ],
])("a list that %s says nothing before its filter", (_, status) => {
  expect(says({ status })).toEqual([]);
});

test("a list that loads says how much it has, quietly, and one that waits for a stream slot says so in amber", () => {
  expect(says({ status: { state: "syncing", loaded: 1850 } })).toEqual([
    { text: "Loading · 1,850", tone: "idle" },
  ]);
  expect(says({ status: { state: "queued" } })).toEqual([
    { text: "Waiting for a stream slot", tone: "warn" },
  ]);
});

test("a list whose own API is down says so itself, since its cluster is not lost", () => {
  const cause = wire("server.unavailable", "the server is not ready", {
    reason: "ServiceUnavailable",
    causes: [],
  });
  expect(says({ status: { state: "stale", cause } }, CUSTOM)).toEqual([
    {
      text: "No updates · reconnecting · ServiceUnavailable",
      tone: "warn",
      tooltip: "the server is not ready · server.unavailable",
    },
  ]);
  expect(says({ status: { state: "stale", cause } })).toEqual([]);
});

test("a list of one part says what its part waits for, which its own state calls stale", () => {
  const unready: PartState[] = [
    { part: { kind: "cluster" }, state: { state: "queued" }, shown: true },
  ];
  expect(
    says({
      status: { state: "stale" },
      parts: { count: 1, omitted: 0, unready },
    }),
  ).toEqual([{ text: "Waiting for a stream slot", tone: "warn" }]);
});

const part = (name: string, state: ViewState, shown = false): PartState => ({
  part: { kind: "namespace", name },
  state,
  shown,
});
const of3 = (...unready: PartState[]): Parts => ({
  count: 3,
  omitted: 0,
  unready,
});
const FORBIDDEN: ViewState = {
  state: "forbidden",
  verb: "list",
  resource: "pods",
};

test("a list says how many of its namespaces are in trouble, and which in its tooltip", () => {
  expect(says({ parts: of3(part("auth", FORBIDDEN)) })).toEqual([
    {
      text: "Forbidden · 1 of 3 namespaces",
      tone: "error",
      tooltip: "auth: You may not list pods. · server.forbidden",
    },
  ]);
});

test("namespaces that list again, or only lost the connection, keep their rows and are not counted among those in trouble", () => {
  const standing = [
    part("ledger", { state: "relisting" }, true),
    part("payments", { state: "stale", cause: refused }, true),
  ];
  expect(says({ status: { state: "stale" }, parts: of3(...standing) })).toEqual(
    [],
  );
  expect(
    says({
      status: { state: "stale" },
      parts: of3(part("auth", FORBIDDEN), ...standing),
    }),
  ).toMatchObject([
    {
      text: "Forbidden · 1 of 3 namespaces",
      tooltip: "auth: You may not list pods. · server.forbidden",
    },
  ]);
});

test("while the whole list connects only the namespaces that do not are told", () => {
  const status: ViewState = { state: "connecting" };
  const connecting = part("auth", { state: "connecting" });
  const broken = part("ledger", { state: "stale", cause: refused });
  expect(says({ status, parts: of3(connecting, broken) })).toEqual([]);
  expect(
    says({
      status,
      parts: of3(connecting, broken, part("payments", FORBIDDEN)),
    }),
  ).toMatchObject([{ text: "Forbidden · 1 of 3 namespaces" }]);
  expect(says({ parts: of3(connecting) })).toMatchObject([
    { text: "Connecting… · 1 of 3 namespaces" },
  ]);
});

test("a list of every namespace that may not read some says of how many it is", () => {
  const omitted = (count: number, rest: number): Partial<ListStatus> => ({
    parts: { count, omitted: rest, unready: [] },
  });
  expect(says(omitted(1, 11))).toEqual([
    {
      text: "1 of 12 namespaces",
      tooltip:
        "Pods in the 1 namespace these credentials may list; 11 others are left out",
    },
  ]);
  expect(says(omitted(4, 1))[0]?.tooltip).toBe(
    "Pods in the 4 namespaces these credentials may list; 1 other is left out",
  );
  expect(says({ ...omitted(1, 11), status: { state: "connecting" } })).toEqual(
    [],
  );
});

test("rows whose health an extension could not tell are counted, before what a list only leaves out, until every row is told", () => {
  const healthUnread = {
    rows: 3,
    extension: "Cluster API",
    message: "no such key: phase",
  };
  const parts: Parts = { count: 1, omitted: 11, unready: [] };
  expect(says({ healthUnread, parts })).toEqual([
    {
      text: "Health unknown for 3 rows",
      tooltip: "Cluster API: no such key: phase",
    },
    expect.objectContaining({ text: "1 of 12 namespaces" }),
  ]);
  const counted = (rows: number) =>
    says({ healthUnread: { ...healthUnread, rows } }).map(({ text }) => text);
  expect(counted(1)).toEqual(["Health unknown for 1 row"]);
  expect(counted(1200)).toEqual(["Health unknown for 1,200 rows"]);
  expect(counted(0)).toEqual([]);
  expect(says({ healthUnread, status: { state: "connecting" } })).toEqual([]);
});

test("a list whose pods were not read says so beside what else it says, once its rows show", () => {
  const joined = { state: "pastShare" } as const;
  const parts: Parts = { count: 1, omitted: 11, unready: [] };
  expect(says({ joined, parts })).toMatchObject([
    { text: "1 of 12 namespaces" },
    {
      text: "Pods not read",
      tooltip:
        "Pods were not read: the list reads more namespaces than its share of the cluster's watches.",
    },
  ]);
  expect(says({ joined, status: { state: "connecting" } })).toEqual([]);
  expect(says({ joined: { state: "read" } })).toEqual([]);
});

test("pods the cluster refused are named by its words", () => {
  const error = new IpcError("server.forbidden", "You may not list pods.");
  expect(unreadPods({ state: "refused", error })).toBe(
    "Pods were not read: You may not list pods. · server.forbidden",
  );
  expect(
    unreadPods({ state: "refusedIn", namespaces: ["b", "c"], error }),
  ).toBe(
    "Pods of b, c were not read: You may not list pods. · server.forbidden",
  );
});

test("the rows are counted in the kind's words, not in the list's title, and not where the list's health counts them", () => {
  const resource = (gvr: Gvr, kind: string): Resource => ({
    gvr,
    kind,
    singular: "",
    shortNames: [],
    subresources: [],
    namespaced: true,
  });
  const CONFIG_MAPS = { group: "", version: "v1", resource: "configmaps" };
  const maps = (rest: Partial<ListStatus>) =>
    rowsOf(
      list({ title: "Settings", ...rest }),
      resource(CONFIG_MAPS, "ConfigMap"),
    );
  expect(maps({ total: 5000 })).toEqual({
    total: "5,000",
    things: "config maps",
  });
  expect(maps({ total: 1 })).toEqual({ total: "1", things: "config map" });
  expect(maps({ status: { state: "syncing", loaded: 3 } })).toBeUndefined();
  expect(
    rowsOf(
      list({ columns: [{ name: "Health", kind: "health", priority: 1 }] }),
      resource(PODS, "Pod"),
    ),
  ).toBeUndefined();
});
