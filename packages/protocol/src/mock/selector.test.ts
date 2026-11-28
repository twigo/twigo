import { expect, test } from "vitest";
import CASES from "../selector-cases.json";
import { parseSelector } from "./selector";

function refusal(selector: string): unknown {
  try {
    parseSelector(selector);
  } catch (error) {
    const { code, message } = error as { code: string; message: string };
    return { code, message };
  }
  return undefined;
}

test("a selector that apimachinery accepts parses", () => {
  expect(CASES.accepted.filter((selector) => refusal(selector))).toEqual([]);
});

test("a selector it refuses says why in the shared cases' words", () => {
  expect(
    CASES.refused.map(({ selector }) => [selector, refusal(selector)]),
  ).toEqual(
    CASES.refused.map(({ selector, message }) => [
      selector,
      { code: "filter.invalid-selector", message },
    ]),
  );
});
