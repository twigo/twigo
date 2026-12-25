import { expect, test } from "vitest";
import type { Run } from "@twigo/protocol";
import { groupItemId, groupOf, gridRuns, itemId, linedIn } from "./items";

const RUNS: readonly Run[] = [
  { of: "caption", lined: false, count: 1 },
  { of: "group", lined: true, count: 2 },
  { of: "group", lined: false, count: 1 },
  { of: "row", lined: true, count: 2 },
  { of: "row", lined: false, count: 3 },
];

test("each run takes the height of its kind, and a second line adds to it", () => {
  const sizes = (parents: Parameters<typeof gridRuns>[1]) =>
    gridRuns(RUNS, parents).map(({ size }) => size);
  expect(sizes({ tree: true })).toEqual([28, 50, 28, 46, 24]);
  expect(sizes({})).toEqual([28, 46, 24, 46, 24]);
  expect(sizes({ owning: true })).toEqual([28, 46, 24, 50, 28]);
  expect(gridRuns(RUNS).map(({ count }) => count)).toEqual([1, 2, 1, 2, 3]);
});

test("an item has a second line as its run says", () => {
  const lined = linedIn(RUNS);
  expect(
    Array.from({ length: 9 }, (_, index) => (lined(index) ? 1 : 0)).join(""),
  ).toBe("011011000");
  expect(linedIn([])(0)).toBe(false);
});

test("a group's item never has a row's id", () => {
  const group = "Deployment.apps/payments/api";
  expect(itemId({ group, open: true })).toBe(groupItemId(group));
  expect(itemId(group)).not.toBe(itemId({ group, open: true }));
  expect(groupOf(groupItemId(group))).toBe(group);
  expect(groupOf("prod-eu/payments/api-0")).toBeUndefined();
  expect(itemId("prod-eu/payments/api-0")).toBe("prod-eu/payments/api-0");
  expect(itemId({ caption: "failing" })).toBe("caption:failing");
});
