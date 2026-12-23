import { expect, test } from "vitest";
import { PLACE_STAGES, TITLE_STAGES } from "./headerStage";

test("the first line drops the kind word before it cuts the name in the middle, the name giving up its hash first", () => {
  expect(
    TITLE_STAGES.map(({ kind, name }) => `${String(kind)} ${name}`),
  ).toEqual(["true whole", "true hash", "false hash", "false middle"]);
});

test("the second line cuts one text at a stage and holds the one before it at its floor", () => {
  expect(
    PLACE_STAGES.map(({ namespace, ownerKind, owner, node }) => [
      namespace,
      ownerKind,
      owner,
      node,
    ]),
  ).toEqual([
    ["whole", true, "whole", "whole"],
    ["whole", true, "whole", "cut"],
    ["whole", true, "cut", "floor"],
    ["whole", false, "cut", "floor"],
    ["whole", false, "cut", "left"],
    ["cut", false, "floor", "left"],
  ]);
});
