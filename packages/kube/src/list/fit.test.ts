import { expect, test } from "vitest";
import type { Column } from "@twigo/protocol";
import { leaving, type Leaver } from "@twigo/ui";
import { columnRule } from "../columns";
import { PODS } from "../kinds";
import { drawn } from "./drawn";
import { fitGrid } from "./fit";

const column = (
  name: string,
  kind: Column["kind"] = "string",
  priority = 0,
): Column => ({ name, kind, priority });

const POD_COLUMNS: readonly Column[] = [
  column("Name"),
  column("Namespace"),
  column("Ready"),
  column("Status"),
  column("Restarts", "integer"),
  column("Node", "string", 1),
  column("CPU", "cpu"),
  column("Memory", "memory"),
  column("Age", "age"),
];

const leavers = (columns: readonly Column[]): Leaver[] =>
  columns
    .filter(({ name }) => name !== "Name")
    .map((each) => {
      const rule = columnRule(PODS, each);
      return {
        name: each.name,
        width: rule.width,
        drop: rule.drop,
        ...(rule.into && { into: rule.into }),
      };
    });

const NAME = columnRule(PODS, column("Name")).width;
const total = (columns: readonly Leaver[]) =>
  columns.reduce((sum, { width }) => sum + width, NAME);

test("a pod list gives up Node, Memory, CPU, Age, Namespace, Restarts, Ready and last Status as it narrows, and never Name", () => {
  const all = leavers(POD_COLUMNS);
  const order: string[] = [];
  for (let room = total(all); room >= 0; room--) {
    for (const name of leaving(NAME, all, room))
      if (!order.includes(name)) order.push(name);
  }
  expect(order).toEqual([
    "Node",
    "Memory",
    "CPU",
    "Age",
    "Namespace",
    "Restarts",
    "Ready",
    "Status",
  ]);
});

test("what is shown depends on the room alone: widening brings back the same columns, last gone first", () => {
  const all = leavers(POD_COLUMNS);
  const kept = (room: number) => {
    const gone = leaving(NAME, all, room);
    return all.filter(({ name }) => !gone.has(name)).map(({ name }) => name);
  };
  const rooms = Array.from({ length: 1200 }, (_, at) => at);
  const narrowing = rooms.map(kept);
  const widening = [...rooms].reverse().map(kept).reverse();
  expect(widening).toEqual(narrowing);
  for (let at = 1; at < narrowing.length; at++) {
    const before = narrowing[at - 1] ?? [];
    expect(narrowing[at]).toEqual(expect.arrayContaining(before));
  }
  expect(kept(total(all))).toEqual(all.map(({ name }) => name));
  expect(kept(total(all) - 1)).not.toContain("Node");
});

test("the fixed width counts, and a room that holds everything drops nothing", () => {
  const all = leavers(POD_COLUMNS);
  expect(leaving(NAME, all, total(all)).size).toBe(0);
  expect(leaving(NAME, all, Number.POSITIVE_INFINITY).size).toBe(0);
  expect(leaving(NAME + 500, all, total(all)).size).toBeGreaterThan(0);
});

const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };
const DEPLOYMENT_COLUMNS = [
  column("Name"),
  column("Namespace"),
  column("Ready"),
  column("Age", "age"),
];
const fitted = (room: number, widths: Readonly<Record<string, number>> = {}) =>
  fitGrid({
    chosen: DEPLOYMENT_COLUMNS.map((each, index) => ({
      index,
      ...drawn(DEPLOYMENTS, DEPLOYMENT_COLUMNS, each, index, false),
    })),
    widths,
    room,
    metrics: null,
    sort: null,
  });
const podsOf = (grid: ReturnType<typeof fitted>) => ({
  width: grid.gridColumns.find(({ id }) => id === "Pods")?.width,
  bare: grid.byName.get("Pods")?.bare === true,
});

test("a list of a kind that wants pods gives up the shares of its Pods after Age and Namespace, and a wider room only brings back", () => {
  const shows = (room: number) => {
    const grid = fitted(room);
    return [
      ...grid.byName.keys(),
      ...(grid.byName.has("Pods") && !podsOf(grid).bare ? ["shares"] : []),
    ];
  };
  const seen: string[][] = [];
  for (let room = 700; room >= 0; room--) {
    const now = shows(room);
    const before = seen[seen.length - 1];
    if (before?.join() === now.join()) continue;
    if (before) expect(before).toEqual(expect.arrayContaining(now));
    seen.push(now);
  }
  expect(seen).toEqual([
    ["Name", "Namespace", "Pods", "Age", "shares"],
    ["Name", "Namespace", "Pods", "shares"],
    ["Name", "Pods", "shares"],
    ["Name", "Pods"],
    ["Name"],
  ]);
});

test("pods grouped by workload give up the tracks of both measures at once before a column, and Restarts before the shares of their Pods", () => {
  const columns = [
    ...["Name", "Ready", "Status", "Restarts"].map((name) => column(name)),
    column("CPU", "cpu"),
    column("Memory", "memory"),
  ];
  const at = (room: number) => {
    const { byName } = fitGrid({
      chosen: columns
        .map((each, index) => ({
          index,
          ...drawn(PODS, columns, each, index, true),
        }))
        .filter(({ name }) => name !== "Ready"),
      widths: {},
      room,
      metrics: null,
      sort: null,
    });
    return [...byName.values()]
      .slice(1)
      .map(({ name, bare }) => (bare ? `${name} alone` : name))
      .join();
  };
  const seen = new Set<string>();
  for (let room = 900; room >= 380; room--) seen.add(at(room));
  expect([...seen]).toEqual([
    "Pods,Restarts,CPU,Memory",
    "Pods,Restarts,CPU alone,Memory alone",
    "Pods,Restarts,CPU alone",
    "Pods,Restarts",
    "Pods",
    "Pods alone",
  ]);
});

test("a Pods column too narrow for its shares holds the ratio alone, and one the room made so is no wider than that", () => {
  expect(podsOf(fitted(1000, { Pods: 300 }))).toEqual({
    width: 300,
    bare: false,
  });
  expect(podsOf(fitted(1000, { Pods: 108 }))).toEqual({
    width: 108,
    bare: true,
  });
  const narrow = fitted(300, { Pods: 300 });
  expect(podsOf(narrow)).toEqual({ width: 88, bare: true });
  expect(narrow.widths).toEqual({ Pods: 88 });
});

test("a Pods column made wider never leaves a list that a narrower one stays in", () => {
  const drawn = [100, 219, 221, 237, 238, 260].map(
    (Pods) => podsOf(fitted(400, { Pods })).width,
  );
  expect(drawn).not.toContain(undefined);
});

test("a fit of a Pods column keeps the room of the shares it shows, and none where it shows the ratio alone", () => {
  const fits = (room: number) =>
    fitted(room).gridColumns.find(({ id }) => id === "Pods")?.fits;
  expect(fits(1000)).toBe(238);
  expect(fits(300)).toBeUndefined();
});
