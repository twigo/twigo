import { act } from "@testing-library/react";
import { expect, test } from "vitest";
import {
  ACCESS,
  catalog as catalogOf,
  context,
  createFake,
  plan,
} from "@twigo/protocol/testing";
import { stored, testWorkbench, threeSpaces } from "../fake";
import { StateStore } from "../state/store";
import { confirmAsking } from "../testing";
import { ContextColors } from "./colors";
import { SET_SPACE_COLOR } from "./colorCommand";
import { SET_CONTEXT_ENVIRONMENT } from "./modeCommands";

test("a kubeconfig's colour comes first, then the one chosen in Twigo, then one from the name", async () => {
  const workbench = await testWorkbench(threeSpaces());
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
  const fake = threeSpaces();
  fake.action(
    plan({ id: 1, friction: { kind: "atOnce" } }),
    [{ state: "done", text: "Done", undoUntil: null }],
    (request) =>
      request.action === "setEnvironment" && request.environment !== null,
  );
  fake.action(
    plan({ id: 2, friction: { kind: "confirm" } }),
    [{ state: "done", text: "Done", undoUntil: null }],
    (request) =>
      request.action === "setEnvironment" && request.environment === null,
  );
  const workbench = await testWorkbench(fake);
  const { colors, commands, keys, quickAccess } = workbench;
  const automatic = colors.of("qa");
  await act(() =>
    commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
      context: "qa",
      value: "production",
    }),
  );
  expect(fake.requests("command_plan")).toEqual([
    { action: "setEnvironment", context: "qa", environment: "production" },
  ]);
  act(() => {
    fake.contexts(
      context("qa", {
        access: { ...ACCESS.production, mode: "read-only" },
      }),
    );
  });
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
  act(() => {
    fake.contexts(context("qa", { access: ACCESS.unmarked }));
  });
  expect(colors.of("qa")).toBe(automatic);
});

test("a colour from a name is the same in every window, and a chosen one is kept", async () => {
  const fake = threeSpaces();
  const first = await testWorkbench(fake);
  const names = ["qa", "kind-local", "a", "b", "c", "d", "e", "f"];
  const before = names.map((name) => first.colors.of(name));
  expect(before).not.toContain("red");
  expect(before).not.toContain("yellow");
  first.colors.choose("kind-local", "purple");
  await first.state.settled();

  const reloaded = createFake();
  reloaded.reply("state_load", stored(fake));
  const state = await StateStore.load(reloaded, () => undefined);
  const again = new ContextColors(first.catalog, state);
  expect(
    names.filter((name) => name !== "kind-local").map((name) => again.of(name)),
  ).toEqual(before.filter((_, index) => names[index] !== "kind-local"));
  expect(again.of("kind-local")).toBe("purple");
});

test("the colour command picks for the space whose row's menu ran it and leaves a kubeconfig's colour", async () => {
  const workbench = await testWorkbench(threeSpaces());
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

test("the colour command does nothing for a space the side bar no longer shows", async () => {
  const fake = threeSpaces();
  const workbench = await testWorkbench(fake);
  act(() => {
    fake
      .stream("contexts_watch")
      .push(
        catalogOf(...fake.contexts().filter(({ name }) => name !== "staging")),
      );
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
