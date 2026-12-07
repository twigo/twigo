import { expect, test } from "vitest";
import { overlay } from "./overlay";

const base = (key: string) => (key === "base" ? "from base" : undefined);

test("an overlay answers its own keys, even with undefined, and passes the others on", () => {
  const lookup = overlay(base, { own: true, nothing: undefined, base: "mine" });
  expect(lookup("own")).toBe(true);
  expect(lookup("nothing")).toBeUndefined();
  expect(lookup("base")).toBe("mine");
  expect(lookup("other")).toBeUndefined();
});

test.each(["constructor", "toString", "__proto__", "hasOwnProperty"])(
  "%s is no key of an overlay",
  (key) => {
    const lookup = overlay((asked) => (asked === key ? "base" : undefined), {
      own: true,
    });
    expect(lookup(key)).toBe("base");
  },
);
