import { describe, expect, test } from "vitest";
import cases from "./when-cases.json";
import { MAX_TERMS, WhenTooLarge } from "./form";
import {
  evaluate,
  parseWhen,
  parseWhenKeys,
  WhenSyntaxError,
  type When,
} from "./when";

const lookup = (key: string) => {
  const context = new Map(Object.entries(cases.context));
  return context.get(key);
};

function described(when: When) {
  return JSON.parse(
    JSON.stringify(when, (_, value: unknown) =>
      value instanceof RegExp
        ? { source: value.source, flags: value.flags }
        : value,
    ),
  ) as unknown;
}

describe("parse", () => {
  test.each(cases.parse)("$source", (found) => {
    if ("tree" in found) {
      expect(described(parseWhen(found.source))).toEqual(found.tree);
      return;
    }
    expect(() => parseWhen(found.source)).toThrow(
      expect.objectContaining({ offset: found.offset }) as Error,
    );
    expect(() => parseWhen(found.source)).toThrow(WhenSyntaxError);
  });
});

describe("evaluate", () => {
  test.each(cases.evaluate)("$source is $holds", ({ source, holds }) => {
    const when = parseWhen(source);
    expect(evaluate(when, lookup)).toBe(holds);
    expect(evaluate(when, lookup)).toBe(holds);
  });
});

describe("keys", () => {
  test.each([
    ["a || !a", ["a"], { op: "true" }],
    ["b && false && c", ["b", "c"], { op: "false" }],
    ["x == y && !(z =~ /w/) && n >= 2", ["x", "z", "n"], undefined],
    ["k in l && m not in l && true", ["k", "l", "m"], undefined],
  ])("%s names %j as written", (source, keys, form) => {
    const parsed = parseWhenKeys(source);
    expect(parsed.keys).toEqual(keys);
    if (form) expect(parsed.when).toEqual(form);
  });
});

describe("size", () => {
  const keys = (count: number) =>
    Array.from({ length: count }, (_, at) => `k${String(at)}`);
  const pairs = (count: number) =>
    keys(count).map((key) => `(${key}a || ${key}b)`);

  test.each([
    ["alternatives that all hold together", pairs(12).join(" && ")],
    [
      "a negated disjunction of conjunctions",
      `!(${keys(12)
        .map((key) => `${key}a && ${key}b`)
        .join(" || ")})`,
    ],
  ])("%s, whose form doubles with each pair, is too large", (_, source) => {
    expect(() => parseWhen(source)).toThrow(WhenTooLarge);
  });

  test("a few alternatives are no problem, nor are a thousand keys", () => {
    expect(() => parseWhen(pairs(4).join(" && "))).not.toThrow();
    expect(() => parseWhen(keys(1000).join(" || "))).not.toThrow();
    expect(() => parseWhen(keys(MAX_TERMS + 1).join(" && "))).toThrow(
      WhenTooLarge,
    );
  });
});
