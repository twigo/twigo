import { expect, test } from "vitest";
import { leaving, type Leaver } from "./leaving";

test("among columns of one rank the right-hand one goes first, and a column nobody ranked goes before every ranked one", () => {
  const all: Leaver[] = [
    { name: "a", width: 100, drop: 0 },
    { name: "b", width: 100, drop: 2 },
    { name: "c", width: 100, drop: 0 },
    { name: "d", width: 100, drop: 2 },
  ];
  expect([...leaving(0, all, 399)]).toEqual(["c"]);
  expect([...leaving(0, all, 299)]).toEqual(["c", "a"]);
  expect([...leaving(0, all, 199)]).toEqual(["c", "a", "d"]);
});

test("a width the user dragged is the width a column takes", () => {
  const wide: Leaver[] = [
    { name: "Status", width: 400, drop: 8 },
    { name: "Age", width: 64, drop: 4 },
  ];
  expect([...leaving(160, wide, 600)]).toEqual(["Age"]);
  expect([...leaving(160, wide, 500)]).toEqual(["Age", "Status"]);
});

test("a column that goes into another leaves it the room for the value, and takes the room with it", () => {
  const ready: Leaver = {
    name: "Ready",
    width: 56,
    drop: 7,
    into: { column: "Status", room: 24 },
  };
  const status: Leaver = { name: "Status", width: 160, drop: 8 };
  expect(leaving(160, [ready, status], 376).size).toBe(0);
  expect([...leaving(160, [ready, status], 375)]).toEqual(["Ready"]);
  expect([...leaving(160, [ready, status], 344)]).toEqual(["Ready"]);
  expect([...leaving(160, [ready, status], 343)]).toEqual(["Ready", "Status"]);
  expect([...leaving(160, [ready], 200)]).toEqual(["Ready"]);
});
