import { expect, test, vi } from "vitest";
import { createFake, extensions } from "@twigo/protocol/testing";
import { installing, spoken, used } from "../../test/fake";
import { UserExtensions } from "./service";

const inCaption = (group: string, title: string) => ({ group, title });

test("the place of a kind is the first extension's that gives one, and a kind of the built-in sections takes none", async () => {
  const fake = installing([
    used("first", [
      spoken("example.com", "Widget", "widgets", inCaption("Factory", "Parts")),
      spoken("", "Pod", "pods", inCaption("Factory", "Workers")),
      spoken("example.com", "Gear", "gears"),
    ]),
    {
      name: "broken",
      icon: null,
      file: { state: "refused", at: "line 3", message: "unknown key" },
    },
    used("second", [
      spoken("example.com", "Widget", "widgets", inCaption("Shop", "Goods")),
      spoken("example.com", "Gear", "gears", inCaption("Shop", "Cogs")),
    ]),
  ]);
  const service = new UserExtensions({ backend: fake, report: vi.fn() });
  expect(service.current).toBeUndefined();
  await vi.waitFor(() => {
    expect(service.current?.installed).toHaveLength(3);
  });
  const title = (group: string, resource: string, kind: string) =>
    service.title({ group, resource }, kind);
  expect(title("example.com", "widgets", "Widget")).toBe("Parts");
  expect(title("example.com", "gears", "Gear")).toBe("Cogs");
  expect(title("", "pods", "Pod")).toBe("Pods");
  expect([...service.places.keys()]).toEqual([
    "example.com/widgets",
    "example.com/gears",
  ]);
});

test("a watch that fails is reported and is an empty set, which what its channel sends later replaces", async () => {
  const fake = createFake();
  fake.refuse("extensions_watch", "internal.panic");
  const report = vi.fn();
  const service = new UserExtensions({ backend: fake, report });
  await vi.waitFor(() => {
    expect(service.current).toEqual({ folder: "", installed: [] });
  });
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({ code: "internal.panic" }),
  );

  fake.stream("extensions_watch").push(extensions(used("late", [])));
  expect(service.current?.installed.map(({ name }) => name)).toEqual(["late"]);
});
