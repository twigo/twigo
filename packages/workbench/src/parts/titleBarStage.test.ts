import { expect, test } from "vitest";
import {
  BAR_GAP,
  breadcrumbRoom,
  titleBarStage,
  TRAFFIC_LIGHTS,
  type TitleBarWidths,
} from "./titleBarStage";

const WIDTHS: TitleBarWidths = {
  lead: TRAFFIC_LIGHTS,
  crumbs: 400,
  goTo: 100,
  folded: 60,
};

const STAGES: Record<string, string> = {
  "false false": "unfolded",
  "true false": "go to",
  "true true": "go to, chip",
};

const stageName = (width: number, widths: TitleBarWidths = WIDTHS) => {
  const { goToFolded, chipFolded } = titleBarStage(width, widths);
  return (
    STAGES[`${String(goToFolded)} ${String(chipFolded)}`] ??
    "a state that should not occur"
  );
};

const stagesAsItNarrows = (widths: TitleBarWidths = WIDTHS) => {
  const seen: string[] = [];
  for (let width = 1800; width > 300; width--) {
    const stage = stageName(width, widths);
    if (stage !== seen[seen.length - 1]) seen.push(stage);
  }
  return seen;
};

const firstFoldAt = (widths: TitleBarWidths) => {
  for (let width = 1800; width > 0; width--) {
    if (titleBarStage(width, widths).goToFolded) return width;
  }
  return 0;
};

test("as the bar narrows Go to folds, then the chip folds, and none comes back", () => {
  expect(stagesAsItNarrows()).toEqual(["unfolded", "go to", "go to, chip"]);
});

test("Go to folds where the breadcrumb no longer fits beside it, with the half pixel of each of the three rounded widths, and the chip where it does not fit beside the folded Go to", () => {
  const whole = TRAFFIC_LIGHTS + WIDTHS.crumbs + BAR_GAP + WIDTHS.goTo;
  expect(stageName(whole + 2)).toBe("unfolded");
  expect(stageName(whole + 1)).toBe("go to");
  const folded = TRAFFIC_LIGHTS + WIDTHS.crumbs + BAR_GAP + WIDTHS.folded;
  expect(stageName(folded + 2)).toBe("go to");
  expect(stageName(folded + 1)).toBe("go to, chip");
});

test("a longer breadcrumb folds at a wider bar, and so does more standing before it", () => {
  const wide = firstFoldAt(WIDTHS);
  expect(wide).toBeGreaterThan(0);
  expect(firstFoldAt({ ...WIDTHS, crumbs: 500 })).toBeGreaterThan(wide);
  expect(firstFoldAt({ ...WIDTHS, lead: 114 })).toBe(wide + 30);
});

test("a bar or a part not yet measured shows everything", () => {
  expect(stageName(0)).toBe("unfolded");
  expect(stageName(500, { ...WIDTHS, crumbs: 0 })).toBe("unfolded");
  expect(stageName(500, { ...WIDTHS, goTo: 0 })).toBe("unfolded");
  expect(stageName(500, { ...WIDTHS, folded: 0 })).toBe("unfolded");
});

test("a part stays as it is only where the layout fits, whichever way the widths were rounded", () => {
  const goTos = [99.5, 100.02, 100.49];
  const folds = [59.5, 60.02, 60.49];
  const wrong: string[] = [];
  for (const crumbs of [400.13, 400.5, 400.87]) {
    for (const goTo of goTos) {
      for (const folded of folds) {
        for (let width = 600; width < 1100; width += 0.0625) {
          const stage = titleBarStage(Math.round(width), {
            lead: TRAFFIC_LIGHTS,
            crumbs: Math.round(crumbs),
            goTo: Math.round(goTo),
            folded: Math.round(folded),
          });
          const room = breadcrumbRoom(width, stage.goToFolded ? folded : goTo);
          if (!stage.chipFolded && TRAFFIC_LIGHTS + crumbs > room) {
            wrong.push(
              `${String(width)} ${String(crumbs)} ${String(goTo)} ${String(folded)}`,
            );
          }
        }
      }
    }
  }
  expect(wrong).toEqual([]);
});
