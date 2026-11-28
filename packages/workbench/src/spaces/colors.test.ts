import { act } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import type { Catalog, Context } from "@twigo/protocol";
import { createMockBackend, UNMARKED } from "@twigo/protocol/testing";
import { StateStore } from "../state/store";
import { confirmAsking, testWorkbench } from "../testing";
import { ContextColors } from "./colors";
import { SET_SPACE_COLOR } from "./colorCommand";
import { SET_CONTEXT_ENVIRONMENT } from "./modeCommands";

test("a kubeconfig's colour comes first, then the one chosen in Twigo, then one from the name", async () => {
  const workbench = await testWorkbench();
  const { colors } = workbench;
  expect(colors.of("prod-eu")).toBe("red");
  expect(colors.source("prod-eu")).toBe("kubeconfig");

  const automatic = colors.of("qa");
  expect(colors.source("qa")).toBe("automatic");
  expect(["blue", "purple", "green", "orange"]).toContain(automatic);

  colors.choose("qa", "red");
  expect(colors.of("qa")).toBe("red");
  expect(colors.source("qa")).toBe("chosen");
  colors.choose("prod-eu", "blue");
  expect(colors.of("prod-eu")).toBe("red");

  colors.choose("qa", undefined);
  expect(colors.of("qa")).toBe(automatic);
});

test("an environment type colours a context nothing else colours, and Automatic goes back to it", async () => {
  const workbench = await testWorkbench();
  const { colors, commands, keys, quickAccess } = workbench;
  const automatic = colors.of("qa");
  await act(() =>
    commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
      context: "qa",
      value: "production",
    }),
  );
  expect(colors.of("qa")).toBe("red");
  expect(colors.source("qa")).toBe("environment");

  colors.choose("qa", "blue");
  expect(colors.source("qa")).toBe("chosen");
  colors.choose("qa", undefined);
  expect(colors.of("qa")).toBe("red");

  await act(() => workbench.spaces.open("qa"));
  const run = commands.execute(SET_SPACE_COLOR, keys.lookup(null));
  await act(() => Promise.resolve());
  const pick = quickAccess.session?.pick;
  expect(pick?.items.find((item) => item.id === "red")?.description).toBe(
    "Current, from its environment type",
  );
  expect(pick?.items.find((item) => item.id === "automatic")?.description).toBe(
    "From its environment type, else its name",
  );
  act(() => {
    pick?.resolve(undefined);
  });
  await run;

  const unmark = commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
    context: "qa",
    value: null,
  });
  await confirmAsking(workbench);
  await act(() => unmark);
  expect(colors.of("qa")).toBe(automatic);
});

test("a colour from a name is the same in every window, and a chosen one is kept", async () => {
  const backend = createMockBackend("ready");
  const first = await testWorkbench("ready", backend);
  const names = ["qa", "kind-local", "a", "b", "c", "d", "e", "f"];
  const before = names.map((name) => first.colors.of(name));
  expect(before).not.toContain("red");
  expect(before).not.toContain("yellow");
  first.colors.choose("kind-local", "purple");
  await first.state.settled();

  const state = await StateStore.load(backend, () => undefined);
  const again = new ContextColors(first.catalog, state);
  expect(
    names.filter((name) => name !== "kind-local").map((name) => again.of(name)),
  ).toEqual(before.filter((_, index) => names[index] !== "kind-local"));
  expect(again.of("kind-local")).toBe("purple");
});

test("the colour command picks for the space the rail's menu names and leaves a kubeconfig's colour", async () => {
  const workbench = await testWorkbench();
  const { commands, quickAccess, keys, colors } = workbench;
  const run = (space: string) =>
    commands.execute(SET_SPACE_COLOR, keys.lookup(null), space);

  const picking = run("dev");
  await act(() => Promise.resolve());
  const dev = quickAccess.session?.pick;
  expect(dev?.placeholder).toContain("kubeconfig");
  dev?.resolve(dev.items.find((item) => item.id === "blue"));
  await picking;
  expect(colors.of("dev")).toBe("green");

  await act(() => workbench.spaces.open("qa"));
  const again = run("qa");
  await act(() => Promise.resolve());
  const qa = quickAccess.session?.pick;
  expect(qa?.items.map((item) => item.id)).toEqual([
    "red",
    "orange",
    "yellow",
    "green",
    "blue",
    "purple",
    "automatic",
  ]);
  qa?.resolve(qa.items.find((item) => item.id === "yellow"));
  await again;
  expect(colors.of("qa")).toBe("yellow");
});

test("the colour command does nothing for a space the rail no longer shows", async () => {
  const contexts: Context[] = ["prod-eu", "staging", "dev"].map((name) => ({
    name,
    color: null,
    source: "~/.kube/config",
    server: null,
    namespace: null,
    access: UNMARKED,
    problem: null,
  }));
  const backend = createMockBackend("ready");
  let send: ((next: Catalog) => void) | undefined;
  const subscribe = backend.subscribe.bind(backend);
  vi.spyOn(backend, "subscribe").mockImplementation((command, request, on) => {
    if (command !== "contexts_watch") return subscribe(command, request, on);
    send = on;
    return Promise.resolve({ contexts, failures: [] });
  });
  const workbench = await testWorkbench("ready", backend);
  act(() => {
    send?.({
      contexts: contexts.filter((context) => context.name !== "staging"),
      failures: [],
    });
  });
  expect(workbench.spaces.list.map((space) => space.id)).toEqual([
    "prod-eu",
    "dev",
  ]);

  void workbench.commands.execute(
    SET_SPACE_COLOR,
    workbench.keys.lookup(null),
    "staging",
  );
  await act(() => Promise.resolve());
  expect(workbench.quickAccess.session).toBeUndefined();
});
