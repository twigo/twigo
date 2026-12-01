import * as v from "valibot";
import { expect, test, vi } from "vitest";
import type { Backend, StateEntry } from "@twigo/protocol";
import { appKey, spaceKey, spaceKeys } from "./keys";
import { StateStore } from "./store";

const KEPT = appKey("kept", {
  version: 1,
  schema: v.string(),
  fallback: "none",
});
const COUNT = appKey("count", { version: 1, schema: v.number(), fallback: 0 });
const ABSENT = appKey("absent", {
  version: 1,
  schema: v.number(),
  fallback: 7,
});
const A = appKey("a", { version: 1, schema: v.number(), fallback: 0 });
const NAMESPACES = spaceKey("namespaces", {
  version: 1,
  schema: v.array(v.string()),
  fallback: [] as string[],
});
const B = spaceKey("b", {
  version: 1,
  schema: v.array(v.number()),
  fallback: [] as number[],
});

const at = (value: unknown, version = 1) => JSON.stringify({ version, value });

function slowBackend() {
  const sets: StateEntry[][] = [];
  const answers: (() => void)[] = [];
  const backend = {
    invoke: vi.fn((command: string, request: unknown) => {
      if (command === "state_load") {
        return Promise.resolve({
          app: { kept: at("text"), count: at("not a number") },
          spaces: { "prod-eu": { namespaces: at(["default"]) } },
        });
      }
      sets.push(request as StateEntry[]);
      return new Promise<null>((resolve) => answers.push(() => resolve(null)));
    }),
    subscribe: vi.fn(),
  } as unknown as Backend;
  const answer = async () => {
    answers.shift()?.();
    await Promise.resolve();
    await Promise.resolve();
  };
  return { backend, sets, answer };
}

test("reads what was stored, and the fallback where nothing fits", async () => {
  const { backend } = slowBackend();
  const state = await StateStore.load(backend, vi.fn());
  expect(state.get(null, KEPT)).toBe("text");
  expect(state.get(null, COUNT)).toBe(0);
  expect(state.get(null, ABSENT)).toBe(7);
  expect(state.get("prod-eu", NAMESPACES)).toEqual(["default"]);
  expect(state.get("staging", NAMESPACES)).toEqual([]);
});

test("changes in one task go as one set; one set at a time; the latest value wins", async () => {
  const { backend, sets, answer } = slowBackend();
  const state = await StateStore.load(backend, vi.fn());
  state.set(null, A, 1);
  state.set("prod-eu", B, [1]);
  state.set(null, KEPT, "text");
  expect(sets).toHaveLength(0);
  await Promise.resolve();
  expect(sets).toEqual([
    [
      { space: null, key: "a", value: at(1) },
      { space: "prod-eu", key: "b", value: at([1]) },
    ],
  ]);

  state.set(null, A, 2);
  state.set(null, A, 3);
  await Promise.resolve();
  expect(sets).toHaveLength(1);
  await answer();
  expect(sets[1]).toEqual([{ space: null, key: "a", value: at(3) }]);
  expect(state.get(null, A)).toBe(3);

  const settled = state.settled();
  await answer();
  await settled;
  expect(sets).toHaveLength(2);
});

test("a failed set reaches onError, and the next change still goes", async () => {
  const onError = vi.fn();
  const sets: unknown[] = [];
  const backend = {
    invoke: vi.fn((command: string, request: unknown) => {
      if (command === "state_load")
        return Promise.resolve({ app: {}, spaces: {} });
      sets.push(request);
      return sets.length === 1
        ? Promise.reject(new Error("disk full"))
        : Promise.resolve(null);
    }),
    subscribe: vi.fn(),
  } as unknown as Backend;
  const state = await StateStore.load(backend, onError);
  state.set(null, A, 1);
  await state.settled();
  expect(onError).toHaveBeenCalledWith(new Error("disk full"));
  state.set(null, A, 2);
  await state.settled();
  expect(sets).toHaveLength(2);
});

const GREETING = appKey("greeting", {
  version: 3,
  schema: v.object({ name: v.string(), loud: v.boolean() }),
  fallback: { name: "nobody", loud: false },
  migrations: {
    1: (stored) => {
      if (typeof stored !== "string") throw new Error("not a name");
      return { name: stored };
    },
    2: (stored) => ({ ...(stored as object), loud: false }),
  },
});

async function storing(app: Record<string, string>) {
  const backend = {
    invoke: vi.fn((command: string) =>
      Promise.resolve(command === "state_load" ? { app, spaces: {} } : null),
    ),
    subscribe: vi.fn(),
  } as unknown as Backend;
  return StateStore.load(backend, vi.fn());
}

test("a value stored at an earlier version goes through each migration up to the current one", async () => {
  const state = await storing({ greeting: at("Ada", 1) });
  expect(state.get(null, GREETING)).toEqual({ name: "Ada", loud: false });
  const later = await storing({ greeting: at({ name: "Bo" }, 2) });
  expect(later.get(null, GREETING)).toEqual({ name: "Bo", loud: false });
  const current = await storing({
    greeting: at({ name: "Cy", loud: true }, 3),
  });
  expect(current.get(null, GREETING)).toEqual({ name: "Cy", loud: true });
});

test.each([
  ["a value of no version", JSON.stringify({ name: "Ada", loud: true })],
  ["a version this build does not know", at({ name: "Ada", loud: true }, 4)],
  ["a version with no migration from it", at("Ada", 0)],
  ["a migration that throws", at(7, 1)],
  ["a migrated value the schema refuses", at({ name: 3 }, 2)],
])("%s reads as the key's fallback", async (_, text) => {
  const state = await storing({ greeting: text });
  expect(state.get(null, GREETING)).toEqual({ name: "nobody", loud: false });
  expect(state.has(null, GREETING)).toBe(false);
});

test("a value is stored at the key's current version", async () => {
  const { backend, sets } = slowBackend();
  const state = await StateStore.load(backend, vi.fn());
  state.set(null, GREETING, { name: "Ada", loud: true });
  await Promise.resolve();
  expect(sets).toEqual([
    [
      {
        space: null,
        key: "greeting",
        value: at({ name: "Ada", loud: true }, 3),
      },
    ],
  ]);
});

const EDITS = spaceKeys("edits/", {
  version: 1,
  schema: v.string(),
  fallback: "",
});

test("a removed key is no longer read and goes to the backend as no value, once, after a change in the same task", async () => {
  const { backend, sets } = slowBackend();
  const state = await StateStore.load(backend, vi.fn());
  state.set(null, A, 1);
  state.remove(null, A);
  state.remove(null, ABSENT);
  state.remove("prod-eu", NAMESPACES);
  await Promise.resolve();
  expect(sets).toEqual([
    [
      { space: null, key: "a", value: null },
      { space: "prod-eu", key: "namespaces", value: null },
    ],
  ]);
  expect(state.get(null, A)).toBe(0);
  expect(state.has("prod-eu", NAMESPACES)).toBe(false);
});

test("the keys of a family stored in a scope are listed by what follows their prefix", async () => {
  const { backend } = slowBackend();
  const state = await StateStore.load(backend, vi.fn());
  state.set("prod-eu", EDITS.of("twigo://prod-eu/terminal/1"), "one");
  state.set("prod-eu", EDITS.of("twigo://prod-eu/manifest/1"), "two");
  state.set("prod-eu", B, [1]);
  state.set("staging", EDITS.of("twigo://staging/terminal/1"), "three");
  expect(state.suffixes("prod-eu", EDITS)).toEqual([
    "twigo://prod-eu/terminal/1",
    "twigo://prod-eu/manifest/1",
  ]);
  state.remove("prod-eu", EDITS.of("twigo://prod-eu/terminal/1"));
  expect(state.suffixes("prod-eu", EDITS)).toEqual([
    "twigo://prod-eu/manifest/1",
  ]);
});
