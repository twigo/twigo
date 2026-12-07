import { describe, expect, test } from "vitest";
import cases from "./when-cases.json";
import { evaluate, parseWhen, WhenSyntaxError, type When } from "./when";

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
