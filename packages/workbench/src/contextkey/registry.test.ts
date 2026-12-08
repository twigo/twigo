import { expect, test } from "vitest";
import { ContextKeyRegistry } from "./registry";

const key = (name: string) => ({
  key: name,
  type: "boolean" as const,
  description: name,
});

test("a key is its own descriptor, and a family answers the keys under its prefix", () => {
  const registry = new ContextKeyRegistry();
  registry.register([key("a.b"), key("resource.capability.*")]);
  expect(registry.get("a.b")?.key).toBe("a.b");
  expect(registry.get("resource.capability.patch/scale")?.key).toBe(
    "resource.capability.*",
  );
  expect(registry.get("resource.capability")).toBeUndefined();
  expect(registry.get("a")).toBeUndefined();
  expect(registry.all().map((descriptor) => descriptor.key)).toEqual([
    "a.b",
    "resource.capability.*",
  ]);
});

test("names on Object's prototype are no keys", () => {
  const registry = new ContextKeyRegistry();
  registry.register([key("a")]);
  for (const name of ["constructor", "toString", "__proto__"]) {
    expect(registry.get(name)).toBeUndefined();
  }
});

test("a key registered twice, or under a family, or with no shape, is refused", () => {
  const registry = new ContextKeyRegistry();
  registry.register([key("a.b"), key("fam.*")]);
  expect(() => {
    registry.register([key("a.b")]);
  }).toThrow("already registered");
  expect(() => {
    registry.register([key("fam.x")]);
  }).toThrow("already registered");
  expect(() => {
    registry.register([key("fam.*")]);
  }).toThrow("already registered");
  for (const bad of ["", "A", "a.", "a..b", "a-b", "a.b.*.c", "1a"]) {
    expect(() => {
      registry.register([key(bad)]);
    }).toThrow("no shape");
  }
});

test("an extension's keys sit under its own prefix", () => {
  const registry = new ContextKeyRegistry();
  registry.register([key("acme.flag")], "acme");
  expect(() => {
    registry.register([key("other.flag")], "acme");
  }).toThrow("not under acme");
  expect(() => {
    registry.register([key("acmeflag")], "acme");
  }).toThrow("not under acme");
});

test("only a strict registry throws on a key nobody registered", () => {
  const lax = new ContextKeyRegistry();
  const strict = new ContextKeyRegistry(true);
  for (const registry of [lax, strict]) registry.register([key("a")]);
  expect(() => {
    lax.require("b");
  }).not.toThrow();
  expect(() => {
    strict.require("a");
  }).not.toThrow();
  expect(() => {
    strict.require("b");
  }).toThrow("not registered");
});
