import { expect, test } from "vitest";
import { CARD, openingView, places, READABLE_ZOOM, shows } from "./places";

const under = (from: string, ...to: string[]) =>
  to.map((each) => [from, each] as const);

const of = (at: ReadonlyMap<string, { x: number; y: number }>, id: string) =>
  at.get(id) ?? { x: Number.NaN, y: Number.NaN };

const column = (at: ReturnType<typeof places>, ids: string[]) =>
  [...ids].sort((a, b) => of(at, a).y - of(at, b).y);

test("the open object stays at the origin, its owner to its left and what it owns to its right in the core's order", () => {
  const before = places(
    ["o", "w", "b", "c", "d"],
    [...under("o", "w"), ...under("w", "b", "c", "d")],
    "w",
  );
  expect(before.get("w")).toEqual({ x: 0, y: 0 });
  expect(of(before, "o").x).toBeLessThan(0);
  expect(of(before, "b").x).toBeGreaterThan(CARD.width);
  expect(column(before, ["d", "b", "c"])).toEqual(["b", "c", "d"]);

  // One comes before the others, and one of them gets two of its own: fewer
  // edges would cross in another order, which is not taken.
  const after = places(
    ["o", "w", "a", "b", "c", "d", "e", "f"],
    [
      ...under("o", "w"),
      ...under("w", "a", "b", "c", "d"),
      ...under("d", "e"),
      ...under("b", "f"),
      ...under("c", "e"),
      ...under("a", "f"),
    ],
    "w",
  );
  expect(after.get("w")).toEqual({ x: 0, y: 0 });
  expect(column(after, ["d", "c", "b", "a"])).toEqual(["a", "b", "c", "d"]);
});

test("owners that loop are each placed", () => {
  const at = places(
    ["w", "a", "b"],
    [...under("w", "a"), ...under("a", "b"), ...under("b", "a")],
    "w",
  );
  expect([...at.keys()]).toEqual(["w", "a", "b"]);
  expect(of(at, "b").x).toBeGreaterThan(of(at, "a").x);
});

const row = new Map([
  ["o", { x: -362, y: 0 }],
  ["w", { x: 0, y: 0 }],
  ["a", { x: 362, y: 0 }],
]);

const seen = (
  view: { x: number; y: number; zoom: number },
  at: { x: number; y: number },
) => ({ x: at.x * view.zoom + view.x, y: at.y * view.zoom + view.y });

test("a tree that fits is shown whole, in the middle, at its own size at most", () => {
  const view = openingView(row, "w", { width: 1400, height: 700 });
  expect(view.zoom).toBe(1);
  expect(seen(view, of(row, "o")).x).toBe((1400 - (724 + CARD.width)) / 2);
  expect(seen(view, of(row, "w")).y).toBe((700 - CARD.height) / 2);
});

test("a tree too large to read whole opens on the open object, leaving no empty space past its edges", () => {
  const tall = new Map(
    Array.from({ length: 41 }, (_, at) => [`${at}`, { x: 362, y: at * 77 }]),
  ).set("w", { x: 0, y: 1540 });
  const size = { width: 400, height: 500 };
  const view = openingView(tall, "w", size);
  expect(view.zoom).toBe(READABLE_ZOOM);
  const open = seen(view, of(tall, "w"));
  expect(open.x).toBe(16);
  expect(open.y + (CARD.height * view.zoom) / 2).toBeCloseTo(size.height / 2);

  tall.set("w", { x: 0, y: 0 });
  expect(seen(openingView(tall, "w", size), { x: 0, y: 0 }).y).toBe(16);
});

test("a card out of sight moves the view by the least that shows it, and one in sight not at all", () => {
  const size = { width: 800, height: 400 };
  const view = { x: 100, y: 100, zoom: 1 };
  expect(shows(view, { x: 0, y: 0 }, size)).toBe(view);
  expect(shows(view, { x: 600, y: -200 }, size)).toEqual({
    x: 800 - 16 - 600 - CARD.width,
    y: 16 + 200,
    zoom: 1,
  });
  // A card wider than the room shows its start.
  const narrow = shows(view, { x: 600, y: 0 }, { width: 200, height: 400 });
  expect(seen(narrow, { x: 600, y: 0 }).x).toBe(16);
});
