import { expect, test } from "vitest";
import { INITIAL_SNAPSHOT, type ListSnapshot } from "@twigo/protocol";
import { PODS } from "../kinds";
import { FLASH_ROW_LIMIT, FlashTracker } from "./flash";
import { groupItemId } from "./items";

const POD_COLUMNS = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Node", kind: "string", priority: 0 },
  { name: "Restarts", kind: "string", priority: 0 },
] as const;

function changed(seq: number, rows: number, cells = [2]): ListSnapshot {
  return {
    ...INITIAL_SNAPSHOT,
    seq,
    columns: POD_COLUMNS,
    changed: new Map(
      Array.from({ length: rows }, (_, i) => [`r${String(i)}`, cells]),
    ),
  };
}

test("a changed cell flashes through the batches of its second, and is forgotten after", () => {
  const flash = new FlashTracker(PODS);
  flash.record(changed(1, 1), 0);
  flash.record(changed(2, 0), 500);
  expect(flash.of("r0")?.get("Restarts")).toBe(0);
  expect(flash.of("r0")?.get("Node")).toBeUndefined();
  flash.record(changed(3, 0), 1000);
  expect(flash.of("r0")).toBeUndefined();
});

test("with flashes off a batch starts none, the ones on their way end as they would, and the next batch flashes again once they are on", () => {
  const flash = new FlashTracker(PODS);
  flash.record(changed(1, 1), 0);
  flash.record(changed(2, 1, [1]), 500, false);
  expect([...(flash.of("r0") ?? [])]).toEqual([["Restarts", 0]]);
  flash.record(changed(3, 1, [1]), 1000, false);
  expect(flash.of("r0")).toBeUndefined();
  flash.record(changed(4, 1, [1]), 1100);
  expect([...(flash.of("r0") ?? [])]).toEqual([["Node", 1100]]);
});

test("a row's flashes stay the same map until one of them starts or ends, and a row with none has none", () => {
  const flash = new FlashTracker(PODS);
  flash.record(changed(1, 1), 0);
  const first = flash.of("r0");
  flash.record(changed(2, 0), 500);
  expect(flash.of("r0")).toBe(first);
  flash.record(changed(3, 1, [1]), 600);
  const both = flash.of("r0");
  expect(both).not.toBe(first);
  expect([...(both ?? [])]).toEqual([
    ["Restarts", 0],
    ["Node", 600],
  ]);
  flash.record(changed(4, 0), 1000);
  expect([...(flash.of("r0") ?? [])]).toEqual([["Node", 600]]);
  expect(flash.of("r1")).toBeUndefined();
});

test("a flash stays with its column when the columns change within its second", () => {
  const flash = new FlashTracker(PODS);
  flash.record(changed(1, 1), 0);
  flash.record(
    {
      ...changed(2, 0),
      columns: [
        POD_COLUMNS[0],
        { name: "CPU", kind: "cpu", priority: 0 },
        POD_COLUMNS[1],
        POD_COLUMNS[2],
      ],
    },
    500,
  );
  expect([...(flash.of("r0") ?? [])]).toEqual([["Restarts", 0]]);
});

test("a batch that changes more rows than the limit flashes nothing", () => {
  const flash = new FlashTracker(PODS);
  flash.record(changed(1, FLASH_ROW_LIMIT), 0);
  expect(flash.of("r0")?.get("Restarts")).toBe(0);
  flash.record(changed(2, FLASH_ROW_LIMIT + 1), 100);
  expect(flash.of("r0")?.get("Restarts")).toBe(0);
  expect(flash.of(`r${String(FLASH_ROW_LIMIT)}`)).toBeUndefined();
});

test("the same snapshot is recorded once", () => {
  const flash = new FlashTracker(PODS);
  const snapshot = changed(1, 1);
  flash.record(snapshot, 0);
  flash.record(snapshot, 1500);
  expect(flash.of("r0")?.get("Restarts")).toBe(0);
});

test("a measure that moves at every poll flashes nothing and counts for no row", () => {
  const columns = [
    { name: "Name", kind: "string", priority: 0 },
    { name: "Restarts", kind: "string", priority: 0 },
    { name: "CPU", kind: "cpu", priority: 0 },
  ] as const;
  const rows = (cells: number[], count: number): ListSnapshot => ({
    ...INITIAL_SNAPSHOT,
    seq: count + cells.length,
    columns,
    changed: new Map(
      Array.from({ length: count }, (_, i) => [`r${String(i)}`, cells]),
    ),
  });
  const flash = new FlashTracker(PODS);
  flash.record(rows([2], FLASH_ROW_LIMIT + 5), 0);
  expect(flash.of("r0")).toBeUndefined();
  flash.record(rows([1, 2], 1), 100);
  expect(flash.of("r0")?.get("Restarts")).toBe(100);
  expect(flash.of("r0")?.get("CPU")).toBeUndefined();
  flash.record(rows([1, 2], FLASH_ROW_LIMIT), 200);
  expect(flash.of("r1")?.get("Restarts")).toBe(200);
});

test("Pods flashes for the cells it draws: a workload's ratio and not its status word, a pod's both, and what a DaemonSet wants", () => {
  const columns = ["Ready", "Status", "Node"].map(
    (name) => ({ name, kind: "string", priority: 0 }) as const,
  );
  const flash = new FlashTracker(PODS);
  flash.record(
    {
      ...INITIAL_SNAPSHOT,
      seq: 1,
      columns,
      changed: new Map([
        ["pod", [1]],
        ["moved", [2]],
      ]),
      changedGroups: new Map([
        ["ready", [0]],
        ["word", [1]],
      ]),
    },
    0,
  );
  const flashes = (id: string) => flash.of(id)?.has("Pods") ?? false;
  expect(flashes("pod")).toBe(true);
  expect(flashes("moved")).toBe(false);
  expect(flashes(groupItemId("ready"))).toBe(true);
  expect(flashes(groupItemId("word"))).toBe(false);

  const daemonSets = new FlashTracker({
    group: "apps",
    version: "v1",
    resource: "daemonsets",
  });
  daemonSets.record(
    {
      ...INITIAL_SNAPSHOT,
      seq: 1,
      columns: ["Desired", "Current"].map((name) => ({
        name,
        kind: "integer",
        priority: 0,
      })),
      changed: new Map([
        ["wants", [0]],
        ["has", [1]],
      ]),
    },
    0,
  );
  expect(daemonSets.of("wants")?.has("Pods")).toBe(true);
  expect(daemonSets.of("has")?.has("Pods")).toBe(false);

  const others = new FlashTracker({
    group: "example.com",
    version: "v1",
    resource: "podsets",
  });
  others.record(
    {
      ...INITIAL_SNAPSHOT,
      seq: 1,
      columns: ["Ready", "Pods"].map((name) => ({
        name,
        kind: "string",
        priority: 0,
      })),
      changed: new Map([["set", [0]]]),
    },
    0,
  );
  expect([...(others.of("set")?.keys() ?? [])]).toEqual(["Ready"]);
});
