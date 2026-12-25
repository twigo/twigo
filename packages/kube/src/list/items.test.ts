import { expect, test } from "vitest";
import type { Run } from "@twigo/protocol";
import { groupItemId, groupOf, gridRuns, itemId } from "./items";

const RUNS: readonly Run[] = [
  { of: "caption", lined: false, count: 1 },
  { of: "group", lined: true, count: 2 },
  { of: "group", lined: false, count: 1 },
  { of: "row", lined: true, count: 2 },
  { of: "row", lined: false, count: 3 },
];

test("each run takes the height of its kind, and a second line adds to it", () => {
  expect(gridRuns(RUNS).map(({ size }) => size)).toEqual([28, 46, 24, 46, 24]);
  expect(gridRuns(RUNS).map(({ count }) => count)).toEqual([1, 2, 1, 2, 3]);
  expect(gridRuns(RUNS).map(({ lined }) => lined)).toEqual(
    RUNS.map(({ lined }) => lined),
  );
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
