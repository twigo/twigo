import { expect, test } from "vitest";
import {
  BAR_GAP,
  breadcrumbRoom,
  EVERY_FOLDS,
  isFolded,
  titleBarStage,
  TRAFFIC_LIGHTS,
  type TitleBarWidths,
} from "./titleBarStage";

const WIDTHS: TitleBarWidths = {
  lead: TRAFFIC_LIGHTS,
  crumbs: 400,
  ends: [300, 260, 200, 90],
};

const foldedAt = (width: number, widths: TitleBarWidths = WIDTHS) => {
  const { folds, chipFolded } = titleBarStage(width, widths);
  return [
    ...(["goTo", "sessions", "waits"] as const).filter((part) =>
      isFolded(part, folds),
    ),
    ...(chipFolded ? ["chip"] : []),
  ].join(", ");
};

const STAGES = [
  "",
  "goTo",
  "goTo, sessions",
  "goTo, sessions, waits",
  "goTo, sessions, waits, chip",
];

const firstFoldAt = (widths: TitleBarWidths) => {
  for (let width = 1800; width > 0; width--) {
    if (foldedAt(width, widths) !== "") return width;
  }
  return 0;
};

test("as the bar narrows Go to folds, then the sessions, then what waits, then the chip, and none comes back", () => {
  const seen: string[] = [];
  for (let width = 1800; width > 300; width--) {
    const stage = foldedAt(width);
    if (stage !== seen[seen.length - 1]) seen.push(stage);
  }
  expect(seen).toEqual(STAGES);
});

test("the next part folds where the breadcrumb no longer fits beside the right end as it stands, with the half pixel of each of the three rounded widths", () => {
  for (const folds of EVERY_FOLDS) {
    const whole = TRAFFIC_LIGHTS + WIDTHS.crumbs + BAR_GAP + WIDTHS.ends[folds];
    expect(foldedAt(whole + 2)).toBe(STAGES[folds]);
    expect(foldedAt(whole + 1)).toBe(STAGES[folds + 1]);
  }
});

test("a longer breadcrumb folds at a wider bar, and so does more standing before it", () => {
  const wide = firstFoldAt(WIDTHS);
  expect(wide).toBeGreaterThan(0);
  expect(firstFoldAt({ ...WIDTHS, crumbs: 500 })).toBeGreaterThan(wide);
  expect(firstFoldAt({ ...WIDTHS, lead: TRAFFIC_LIGHTS + 30 })).toBe(wide + 30);
});

test("a bar or a part not yet measured shows everything", () => {
  expect(foldedAt(0)).toBe("");
  expect(foldedAt(500, { ...WIDTHS, crumbs: 0 })).toBe("");
  expect(foldedAt(500, { ...WIDTHS, ends: [0, 260, 200, 90] })).toBe("");
  expect(foldedAt(500, { ...WIDTHS, ends: [300, 260, 200, 0] })).toBe("");
});

test("a part stays as it is only where the layout fits, whichever way the widths were rounded", () => {
  const wrong: string[] = [];
  for (const crumbs of [400.13, 400.5, 400.87]) {
    for (const over of [-0.5, 0.02, 0.49]) {
      const ends = [300 + over, 260 + over, 200 + over, 90 + over] as const;
      for (let width = 550; width < 900; width += 0.0625) {
        const { folds, chipFolded } = titleBarStage(Math.round(width), {
          lead: TRAFFIC_LIGHTS,
          crumbs: Math.round(crumbs),
          ends: [
            Math.round(ends[0]),
            Math.round(ends[1]),
            Math.round(ends[2]),
            Math.round(ends[3]),
          ],
        });
        const room = breadcrumbRoom(width, ends[folds]);
        if (!chipFolded && TRAFFIC_LIGHTS + crumbs > room) {
          wrong.push(`${String(width)} ${String(crumbs)} ${String(over)}`);
        }
      }
    }
  }
  expect(wrong).toEqual([]);
});
