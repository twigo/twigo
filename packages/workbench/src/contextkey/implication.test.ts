import { expect, test } from "vitest";
import { covers } from "./implication";
import { parseWhen, type When } from "./when";

const when = (source: string | undefined): When | undefined =>
  source === undefined ? undefined : parseWhen(source);

test.each<[string | undefined, (string | undefined)[], boolean]>([
  [undefined, [undefined], true],
  ["a", [undefined], true],
  ["a", ["true"], true],
  [undefined, ["a"], false],
  [undefined, [], false],
  ["false", [], true],
  ["a", ["a"], true],
  ["a && b", ["a"], true],
  ["a && b", ["b && a"], true],
  ["a", ["a && b"], false],
  ["a", ["a || b"], true],
  ["a || b", ["a"], false],
  ["a || b", ["a", "b"], true],
  ["a", ["b"], false],
  [undefined, ["w", "!w"], true],
  ["x", ["w", "!w"], true],
  ["x", ["w && y", "!w"], false],
  ["a == 1", ["a == 1"], true],
  ["a == 1", ["a == 2"], false],
  ["a != 1", ["!(a == 1)"], true],
  ["a == 1", ["a != 1", "a == 1"], true],
  ["a == true", ["a"], true],
  ["a not in b", ["!(a in b)"], true],
  ["a >= 1", ["a >= 1"], true],
  ["a >= 1", ["a > 1"], false],
  ["a =~ /x/i", ["a =~ /x/i"], true],
  ["a =~ /x/i", ["a =~ /x/"], false],
  ["a && !a", ["b"], true],
])("%s is covered by %j: %s", (source, others, expected) => {
  expect(covers(when(source), others.map(when))).toBe(expected);
});

test("more facts than can be weighed cover nothing", () => {
  const many = Array.from({ length: 13 }, (_, at) => `k${String(at)}`);
  const all = many.join(" && ");
  expect(covers(when(all), [when(all)])).toBe(false);
  expect(covers(when(many.slice(1).join(" && ")), [when(many[1])])).toBe(true);
});
