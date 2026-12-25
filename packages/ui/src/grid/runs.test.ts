import { renderHook } from "@testing-library/react";
import { expect, test } from "vitest";
import { sizesOf, useSizes, type GridRun } from "./runs";

test("the runs say how many items there are and the height of each, across their boundaries", () => {
  const sizes = sizesOf([
    { count: 1, size: 28 },
    { count: 3, size: 50 },
    { count: 0, size: 99 },
    { count: 2, size: 24 },
  ]);
  expect(sizes.length).toBe(6);
  expect(
    Array.from({ length: sizes.length }, (_, at) => sizes.sizeAt(at)),
  ).toEqual([28, 50, 50, 50, 24, 24]);
});

test("a sequence of many runs finds each item's height, and no runs are no items", () => {
  const runs = Array.from({ length: 1001 }, (_, at) => ({
    count: 2,
    size: at,
    lined: at % 2 === 1,
  }));
  const sizes = sizesOf(runs);
  expect(sizes.length).toBe(2002);
  for (const index of [0, 1, 2, 999, 1000, 1001, 2001]) {
    const run = Math.floor(index / 2);
    expect([sizes.sizeAt(index), sizes.linedAt(index)]).toEqual([
      run,
      run % 2 === 1,
    ]);
  }
  expect(sizesOf([]).length).toBe(0);
  expect(sizesOf([]).linedAt(0)).toBe(false);
});

test("equal runs keep their sizes, and any other give new ones with a new key function", () => {
  const initialProps: readonly GridRun[] = [{ count: 2, size: 24 }];
  const { result, rerender } = renderHook(
    (runs: readonly GridRun[]) => useSizes(runs),
    { initialProps },
  );
  const first = result.current;
  rerender([{ count: 2, size: 24 }]);
  expect(result.current).toBe(first);
  rerender([{ count: 2, size: 46 }]);
  expect(result.current.sizeAt(0)).toBe(46);
  expect(result.current.keyAt).not.toBe(first.keyAt);
  const tall = result.current;
  rerender([{ count: 2, size: 46, lined: true }]);
  expect(result.current.linedAt(0)).toBe(true);
  expect(result.current).not.toBe(tall);
  const lined = result.current;
  rerender([
    { count: 2, size: 46, lined: true },
    { count: 1, size: 24 },
  ]);
  expect(result.current.length).toBe(3);
  expect(result.current).not.toBe(lined);
});
