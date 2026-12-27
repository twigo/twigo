import { expect, test, vi } from "vitest";
import {
  createFake,
  extensions,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { StateStore } from "@twigo/workbench";
import { installing, spoken, used } from "../../test/fake";
import { UserExtensions } from "./service";

const inCaption = (group: string, title: string) => ({ group, title });

const serving = async (backend: FakeBackend, report = vi.fn()) =>
  new UserExtensions({
    backend,
    report,
    state: await StateStore.load(backend, report),
  });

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
      own: true,
      file: { state: "refused", at: "line 3", message: "unknown key" },
    },
    used("second", [
      spoken("example.com", "Widget", "widgets", inCaption("Shop", "Goods")),
      spoken("example.com", "Gear", "gears", inCaption("Shop", "Cogs")),
    ]),
  ]);
  const service = await serving(fake);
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

test("a list of which only the address is known keeps the name it had until the cluster or an extension says one", async () => {
  const gears = { group: "example.com", version: "v1", resource: "gears" };
  const fake = installing([
    used("factory", [
      spoken("example.com", "Widget", "widgets", inCaption("Factory", "Parts")),
    ]),
  ]);
  const service = await serving(fake);
  const served = [
    {
      gvr: gears,
      kind: "Gear",
      singular: "gear",
      shortNames: [],
      subresources: [],
      namespaced: true,
    },
  ];
  expect(service.listTitle(gears, served, "Cogs")).toBe("Cogs");
  await vi.waitFor(() => {
    expect(service.current).toBeDefined();
  });
  expect(service.listTitle(gears, [], "Cogs")).toBe("Cogs");
  expect(service.listTitle(gears, served, "Cogs")).toBe("Gears");
  expect(
    service.listTitle({ ...gears, resource: "widgets" }, [], "Widgets"),
  ).toBe("Parts");
});

test("a watch that fails is reported and is an empty set, which what its channel sends later replaces", async () => {
  const fake = createFake();
  fake.refuse("extensions_watch", "internal.panic");
  const report = vi.fn();
  const service = await serving(fake, report);
  await vi.waitFor(() => {
    expect(service.current).toEqual({
      folder: "",
      installed: [],
      offered: null,
    });
  });
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({ code: "internal.panic" }),
  );
  expect(service.failure?.code).toBe("internal.panic");

  fake.stream("extensions_watch").push(extensions(used("late", [])));
  expect(service.current?.installed.map(({ name }) => name)).toEqual(["late"]);
  expect(service.failure).toBeUndefined();
});
