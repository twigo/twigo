import { expect, test } from "vitest";
import { scopeWords } from "./scope";

test("a scope says its first name and how many follow it, as a chip prints them and as its control is named, all of them in a line, and the tooltip's words", () => {
  expect(scopeWords([])).toEqual({
    name: "All namespaces",
    more: 0,
    shown: "All namespaces",
    label: "All namespaces",
    all: "All namespaces",
    tooltip: "All namespaces",
  });
  expect(scopeWords(["payments"])).toEqual({
    name: "payments",
    more: 0,
    shown: "payments",
    label: "Namespace: payments",
    all: "payments",
    tooltip: "Namespace: payments",
  });
  expect(scopeWords(["auth", "payments", "search"])).toEqual({
    name: "auth",
    more: 2,
    shown: "auth +2",
    label: "Namespaces: auth +2",
    all: "auth, payments, search",
    tooltip: "Namespaces: auth, payments, search",
  });
});
