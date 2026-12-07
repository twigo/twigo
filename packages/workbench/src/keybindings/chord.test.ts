import { expect, test } from "vitest";
import { KeySyntaxError, parseKeys } from "./chord";

test.each(["constructor", "__proto__"])("%s is no named key", (name) => {
  expect(() => parseKeys(`mod+${name}`, "mac")).toThrow(KeySyntaxError);
});
