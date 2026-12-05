import { expect, test } from "vitest";
import { listed } from "./list";

test("a list reads as English: one item alone, two with and, more with commas and a last and", () => {
  expect(listed([])).toBe("");
  expect(listed(["a"])).toBe("a");
  expect(listed(["a", "b"])).toBe("a and b");
  expect(listed(["a", "b", "c"])).toBe("a, b and c");
});
