import { expect, test } from "vitest";
import { columnsIn, template } from "./columns";

const floor = (columns: ReturnType<typeof columnsIn>) =>
  [...template(columns).matchAll(/(\d+)px/g)].reduce(
    (sum, [, px]) => sum + Number(px),
    0,
  );

test("a template takes the room its columns were chosen for, down to the pixel, whichever columns the room keeps", () => {
  const kept = new Set<number>();
  for (let room = 1000; room >= 300; room--) {
    const columns = columnsIn(room);
    expect(floor(columns)).toBeLessThanOrEqual(room);
    if (!kept.has(columns.length)) {
      kept.add(columns.length);
      expect(columnsIn(floor(columns))).toEqual(columns);
      if (columns.length > 2) {
        expect(columnsIn(floor(columns) - 1).length).toBeLessThan(
          columns.length,
        );
      }
    }
  }
  expect([...kept].sort((a, b) => a - b)).toEqual([2, 3, 4, 5, 6]);
});

test("a narrowing page gives up Last used, Logs, State and Namespaces in that order, and never Context or Actions", () => {
  const every = columnsIn(Number.POSITIVE_INFINITY).map(({ name }) => name);
  const order: string[] = [];
  for (let room = 1000; room >= 0; room--) {
    const shown = columnsIn(room).map(({ name }) => name);
    for (const name of every)
      if (!shown.includes(name) && !order.includes(name)) order.push(name);
  }
  expect(order).toEqual(["Last used", "Logs", "State", "Namespaces"]);
});
