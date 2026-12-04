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
