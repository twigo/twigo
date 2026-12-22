import { expect, test, vi } from "vitest";
import type { ContextValue } from "../contextkey/when";
import { Menus } from "./menus";

const lookup =
  (context: Record<string, ContextValue>) =>
  (key: string): ContextValue | undefined =>
    context[key];

test("groups come navigation first, then by name, then the unnamed group", () => {
  const menus = new Menus();
  menus.append("editor/title", { command: "close" });
  menus.append("editor/title", { command: "zoom", group: "z" });
  menus.append("editor/title", { command: "split", group: "a" });
  menus.append("editor/title", { command: "back", group: "navigation" });
  const commands = menus
    .groups("editor/title", lookup({}))
    .map((group) => group.map((item) => item.command));
  expect(commands).toEqual([["back"], ["split"], ["zoom"], ["close"]]);
});

test("items sort by order within a group and keep registration order on ties", () => {
  const menus = new Menus();
  menus.append("panel/title", { command: "c", group: "g", order: 2 });
  menus.append("panel/title", { command: "a", group: "g" });
  menus.append("panel/title", { command: "b", group: "g" });
  menus.append("panel/title", { command: "d", group: "g", order: 1 });
  expect(
    menus.groups("panel/title", lookup({}))[0]?.map((item) => item.command),
  ).toEqual(["a", "b", "d", "c"]);
});

test("an item shows only where its when holds", () => {
  const menus = new Menus();
  menus.append("resource/context", {
    command: "logs",
    when: "resource.kind == Pod",
  });
  expect(
    menus.groups("resource/context", lookup({ "resource.kind": "Pod" })),
  ).toHaveLength(1);
  expect(
    menus.groups("resource/context", lookup({ "resource.kind": "Node" })),
  ).toEqual([]);
});

test("removing an item notifies and drops it", () => {
  const menus = new Menus();
  const listener = vi.fn();
  menus.changes.subscribe(listener);
  const remove = menus.append("panel/title", { command: "x" });
  remove();
  expect(menus.groups("panel/title", lookup({}))).toEqual([]);
  expect(listener).toHaveBeenCalledTimes(2);
});

test("a bad when fails at registration", () => {
  expect(() =>
    new Menus().append("panel/title", { command: "x", when: "a ==" }),
  ).toThrow();
});

test("an item is pinned where its pin holds, and never without a lookup", () => {
  const menus = new Menus();
  menus.append("resource/details", {
    command: "logs",
    pin: "resource.kind == Pod",
  });
  menus.append("resource/details", { command: "delete" });
  const pinned = (context?: Record<string, ContextValue>) =>
    menus
      .groups("resource/details", context && lookup(context))
      .flat()
      .map((item) => [item.command, item.pinned]);
  expect(pinned({ "resource.kind": "Pod" })).toEqual([
    ["logs", true],
    ["delete", false],
  ]);
  expect(pinned({ "resource.kind": "Job" })).toEqual([
    ["logs", false],
    ["delete", false],
  ]);
  expect(pinned()).toEqual([
    ["logs", false],
    ["delete", false],
  ]);
});
