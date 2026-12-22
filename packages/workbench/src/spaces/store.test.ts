import * as v from "valibot";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Context } from "@twigo/protocol";
import {
  ACCESS,
  catalog as catalogOf,
  context,
  createFake,
  space,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { stored } from "../fake";
import { WORKBENCH_KEYS } from "../contextkey/keys";
import { spaceKey } from "../state/keys";
import { StateStore } from "../state/store";
import { strictKeys } from "../testing";
import { Catalog } from "./catalog";
import { DEFAULT_STATE, Spaces } from "./store";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

const TREE = spaceKey("tree", {
  version: 1,
  schema: v.object({ open: v.array(v.string()) }),
  fallback: { open: [] },
});

const at = (value: unknown, version = 1) => JSON.stringify({ version, value });

async function settled<T>(pending: Promise<T>): Promise<T> {
  await vi.runAllTimersAsync();
  return pending;
}

function named(name: string, namespace: string | null): Context {
  return context(name, {
    server: null,
    namespace,
    access: ACCESS.unmarked,
  });
}

const THREE = ["prod-eu", "staging", "dev"].map((name) => named(name, null));
const WITH_LOCAL = [...THREE, named("kind-local", null)];

function listing(contexts: readonly Context[] = THREE): FakeBackend {
  const fake = createFake();
  fake.contexts(...contexts);
  fake.spaces(space("prod-eu"), space("staging"), space("dev"));
  fake.reply("contexts_watch", catalogOf(...contexts));
  return fake;
}

const change = (fake: FakeBackend, next: readonly Context[]) => {
  fake.stream("contexts_watch").push(catalogOf(...next));
};

async function window(fake: FakeBackend = listing()) {
  const keys = strictKeys(...WORKBENCH_KEYS);
  const onError = vi.fn();
  const state = await settled(StateStore.load(fake, onError));
  const catalog = new Catalog(fake);
  const spaces = new Spaces(fake, state, catalog, keys, onError);
  await settled(Promise.all([catalog.watch(), spaces.load()]));
  return { spaces, state, keys, fake, onError };
}

const ids = ({ list }: Spaces) => list.map(({ id }) => id);

function next(first: FakeBackend, contexts?: readonly Context[]): FakeBackend {
  const fake = listing(contexts);
  fake.reply("state_load", stored(first));
  return fake;
}

test("loading selects the first space and sets its context keys", async () => {
  const { spaces, keys } = await window();
  expect(spaces.active?.id).toBe("prod-eu");
  const lookup = keys.lookup(null);
  expect(lookup("context.name")).toBe("prod-eu");
  expect(lookup("space.count")).toBe(3);
  expect(lookup("space.multiContext")).toBe(false);
});

test("the next window comes back to the space, its panel, its namespaces and what a feature keeps in it", async () => {
  const first = await window();
  first.spaces.select("staging");
  first.spaces.setPanel("staging", { visible: true, maximized: true });
  first.spaces.update("staging", (state) => ({
    ...state,
    namespaces: ["payments"],
  }));
  first.spaces.keep("staging", TREE, { open: ["Config"] });
  await settled(first.state.settled());

  const { spaces } = await window(next(first.fake));
  expect(spaces.active?.id).toBe("staging");
  expect(spaces.state("staging").panel).toEqual({
    visible: true,
    maximized: true,
  });
  expect(spaces.state("staging").namespaces).toEqual(["payments"]);
  expect(spaces.kept("staging", TREE)).toEqual({ open: ["Config"] });
  expect(spaces.kept("prod-eu", TREE)).toEqual({ open: [] });
});

test("a change goes to the backend at once, one key per part of the state", async () => {
  const { spaces, fake } = await window();
  const before = fake.calls.length;
  spaces.setPanel("prod-eu", { visible: true });
  spaces.update("prod-eu", (state) => ({ ...state, namespaces: ["a"] }));
  await Promise.resolve();
  expect(fake.calls.slice(before)).toEqual([
    {
      command: "state_set",
      request: [
        {
          space: "prod-eu",
          key: "panel",
          value: at({ visible: true, maximized: false }),
        },
        { space: "prod-eu", key: "namespaces", value: at(["a"]) },
      ],
    },
  ]);
});

test("an update that changes nothing neither notifies nor saves", async () => {
  const { spaces, fake } = await window();
  const before = fake.calls.length;
  const listener = vi.fn();
  spaces.changes.subscribe(listener);
  spaces.setPanel("prod-eu", { visible: false });
  await vi.runAllTimersAsync();
  expect(listener).not.toHaveBeenCalled();
  expect(fake.calls.slice(before)).toEqual([]);
});

test("what a key holds reads back as far as it fits", async () => {
  const fake = listing();
  fake.reply("diagnostics_log", null);
  fake.reply("state_load", {
    app: {},
    spaces: {
      "prod-eu": {
        panel: at({ visible: "yes", maximized: true }),
        namespaces: at(["a", 1]),
        editors: at([]),
      },
    },
  });
  const { spaces } = await window(fake);
  expect(spaces.state("prod-eu")).toEqual({
    ...DEFAULT_STATE,
    panel: { visible: false, maximized: true },
  });
});

test("opening a context without a space adds its space and selects it", async () => {
  const { spaces } = await window(listing(WITH_LOCAL));
  await settled(spaces.open("kind-local"));
  expect(spaces.list.map((space) => space.id)).toContain("kind-local");
  expect(spaces.active?.id).toBe("kind-local");
});

test("opening the same context twice at once adds its space once", async () => {
  const { spaces } = await window(listing(WITH_LOCAL));
  await settled(
    Promise.all([spaces.open("kind-local"), spaces.open("kind-local")]),
  );
  expect(spaces.list.filter((space) => space.id === "kind-local")).toHaveLength(
    1,
  );
  expect(spaces.active?.id).toBe("kind-local");
});

test("a failed save reaches onError", async () => {
  const { spaces, fake, onError } = await window();
  fake.reject("state_set", new Error("disk full"));
  spaces.setPanel("prod-eu", { visible: true });
  await vi.runAllTimersAsync();
  expect(onError).toHaveBeenCalledWith(new Error("disk full"));
});

test("the side bar hides a space whose context no source lists, and shows it again when it comes back", async () => {
  const all = THREE;
  const { spaces, keys, fake } = await window(listing(all));
  expect(spaces.active?.id).toBe("prod-eu");

  change(fake, all.slice(1));
  expect(spaces.list.map((space) => space.id)).toEqual(["staging", "dev"]);
  expect(spaces.active?.id).toBe("staging");
  expect(keys.lookup(null)("space.count")).toBe(2);

  change(fake, all);
  expect(spaces.list.map((space) => space.id)).toEqual([
    "prod-eu",
    "staging",
    "dev",
  ]);
});

test("a space no one scoped starts on the namespace its first context names, else every namespace, and keeps it unwritten", async () => {
  const fake = listing([
    named("prod-eu", "payments"),
    named("staging", null),
    named("dev", null),
  ]);
  const { spaces } = await window(fake);
  expect(spaces.state("prod-eu").namespaces).toEqual(["payments"]);
  expect(spaces.state("staging").namespaces).toEqual([]);
  await vi.runAllTimersAsync();
  const written = fake.requests("state_set").flat();
  expect(written.map(({ key }) => key)).not.toContain("namespaces");
});

test.each([
  ["names none", named("prod-eu", null), []],
  ["names auth", named("prod-eu", "auth"), ["auth"]],
])(
  "a space of several contexts starts on the namespace its first context %s, whatever the others name",
  async (_, first, expected) => {
    const fake = listing([first, named("prod-us", "payments")]);
    fake.reply("spaces_list", [space("pair", ["prod-eu", "prod-us"])]);
    const { spaces } = await window(fake);
    expect(spaces.state("pair").namespaces).toEqual(expected);
  },
);

test("what the person chose stays over the context's namespace, all namespaces too", async () => {
  const contexts = [named("prod-eu", "payments"), named("staging", "auth")];
  const first = await window(listing(contexts));
  first.spaces.update("prod-eu", (state) => ({ ...state, namespaces: [] }));
  first.spaces.update("staging", (state) => ({
    ...state,
    namespaces: ["search"],
  }));
  await settled(first.state.settled());

  const { spaces } = await window(next(first.fake, contexts));
  expect(spaces.state("prod-eu").namespaces).toEqual([]);
  expect(spaces.state("staging").namespaces).toEqual(["search"]);
});

test("a space no one scoped follows its context's namespace as the catalog comes and changes, until the person scopes it", async () => {
  const { spaces, fake } = await window(listing([named("prod-eu", null)]));
  expect(spaces.state("prod-eu").namespaces).toEqual([]);

  change(fake, [named("prod-eu", "payments")]);
  expect(spaces.state("prod-eu").namespaces).toEqual(["payments"]);

  spaces.update("prod-eu", (state) => ({ ...state, namespaces: ["auth"] }));
  change(fake, [named("prod-eu", "checkout")]);
  expect(spaces.state("prod-eu").namespaces).toEqual(["auth"]);
});

test("closing a space takes it off the list, tells who listens, and an active one gives its place to the one beside it", async () => {
  const { spaces, keys, fake } = await window();
  const closed = vi.fn();
  spaces.onClose(closed);

  spaces.select("dev");
  await settled(spaces.close("prod-eu"));
  expect(ids(spaces)).toEqual(["staging", "dev"]);
  expect(spaces.active?.id).toBe("dev");
  expect(keys.lookup(null)("space.count")).toBe(2);
  expect(closed).toHaveBeenLastCalledWith("prod-eu");

  await settled(spaces.open("prod-eu"));
  spaces.select("dev");
  await settled(spaces.close("dev"));
  expect(spaces.active?.id).toBe("prod-eu");
  expect(keys.lookup(null)("context.name")).toBe("prod-eu");

  await settled(spaces.open("dev"));
  await settled(spaces.close("dev"));
  expect(spaces.active?.id).toBe("prod-eu");
  expect(fake.requests("space_close")).toEqual(["prod-eu", "dev", "dev"]);
});

test("a close the core refuses leaves the list as the core has it, and tells nobody", async () => {
  const fake = listing();
  fake.refuse("space_close", "space.not-found");
  const { spaces, keys } = await window(fake);
  const closed = vi.fn();
  spaces.onClose(closed);
  await settled(
    expect(spaces.close("staging")).rejects.toMatchObject({
      code: "space.not-found",
    }),
  );
  expect(ids(spaces)).toEqual(["prod-eu", "staging", "dev"]);
  expect(keys.lookup(null)("space.count")).toBe(3);
  expect(closed).not.toHaveBeenCalled();
});

test.each<[string, (spaces: Spaces) => void]>([
  [
    "an agent opens it",
    (spaces) => {
      spaces.add(space("dev"));
    },
  ],
  [
    "the person goes to what an agent opened in it",
    (spaces) => {
      spaces.show(space("dev"));
    },
  ],
])(
  "a space that comes back as it closes, since %s, goes once the core has closed it, and one beside it is active",
  async (_why, back) => {
    const { spaces } = await window();
    spaces.select("staging");
    const closing = spaces.close("dev");
    back(spaces);
    expect(ids(spaces)).toEqual(["prod-eu", "staging", "dev"]);
    await settled(closing);
    expect(ids(spaces)).toEqual(["prod-eu", "staging"]);
    expect(spaces.active?.id).toBe("staging");
  },
);

test("a space that the core opens for an agent once it has closed it stays", async () => {
  const { spaces, fake } = await window();
  const answer = fake.hold("space_close");
  const closing = spaces.close("dev");
  spaces.add(space("dev"));
  answer.release(null);
  await settled(closing);
  expect(ids(spaces)).toEqual(["prod-eu", "staging", "dev"]);
});

test("a space whose close the core has not answered stays off the list as another close is refused", async () => {
  const { spaces, fake } = await window();
  const answer = fake.hold("space_close");
  const first = spaces.close("dev");
  fake.refuse("space_close", "space.not-found");
  await settled(
    expect(spaces.close("staging")).rejects.toMatchObject({
      code: "space.not-found",
    }),
  );
  expect(ids(spaces)).toEqual(["prod-eu", "staging"]);
  fake.spaces(space("prod-eu"), space("staging"));
  answer.release(null);
  await settled(first);
  expect(ids(spaces)).toEqual(["prod-eu", "staging"]);
});

test("with no space for any listed context, the first context's space opens", async () => {
  const { spaces } = await window(listing([named("kind-local", null)]));
  await vi.runAllTimersAsync();
  expect(spaces.list.map((space) => space.id)).toEqual(["kind-local"]);
  expect(spaces.active?.id).toBe("kind-local");
});

test("the space that stands for a context is its own space of one context, else the first that lists it, else none", async () => {
  const fake = listing();
  fake.reply("spaces_list", [
    { ...space("pair", ["prod-eu", "dev"]), name: "prod-eu + dev" },
    space("dev"),
  ]);
  const { spaces } = await window(fake);
  expect(spaces.ofContext("dev")?.id).toBe("dev");
  expect(spaces.ofContext("prod-eu")?.id).toBe("pair");
  expect(spaces.ofContext("kind-local")).toBeUndefined();
  expect(spaces.get("pair")?.name).toBe("prod-eu + dev");
  expect(spaces.get("nobody")).toBeUndefined();
});
