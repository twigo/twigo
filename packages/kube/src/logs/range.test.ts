import { expect, test } from "vitest";
import { noLines, ticks } from "./range";

test("an empty log says why it is empty", () => {
  const minutes = { type: "seconds", seconds: 900 } as const;
  const title = (...of: Parameters<typeof noLines>) => noLines(...of).title;
  expect(title(true, "running", minutes)).toBe("No lines match");
  expect(title(false, "connecting", minutes)).toBe("No lines yet");
  expect(title(false, "running", minutes)).toBe("No lines in the last 15 min");
  expect(title(false, "running", { type: "start" })).toBe("No lines yet");
  expect(title(false, "ended", minutes)).toBe("No lines");
});

test("the histogram's labels name the day unless it is today", () => {
  const at = (day: number, hour: number, minute = 0) =>
    new Date(2026, 11, day, hour, minute);
  const labels = (from: Date, to: Date, now: Date) =>
    ticks(from.toISOString(), to.toISOString(), now.getTime());
  expect(labels(at(23, 10), at(23, 13), at(23, 13))).toEqual([
    "10:00",
    "11:00",
    "12:00",
    "now",
  ]);
  expect(labels(at(20, 10), at(20, 13), at(23, 13))).toEqual([
    "20 Dec, 10:00",
    "20 Dec, 11:00",
    "20 Dec, 12:00",
    "20 Dec, 13:00",
  ]);
});
