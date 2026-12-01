import { expect, vi } from "vitest";
import type { Backend, StateEntry } from "@twigo/protocol";
import kept from "../../test/kept/state.json";
import { declaredKeys, type Declared, type KeyScope } from "./keys";
import { StateStore } from "./store";

const SPACE = "kept";

function declaring(scope: KeyScope, name: string): Declared | undefined {
  return declaredKeys().find(
    (declared) =>
      declared.scope === scope &&
      (declared.family
        ? name.startsWith(declared.name)
        : declared.name === name),
  );
}

async function storeOf(
  scope: KeyScope,
  stored: Readonly<Record<string, string>>,
  sent: StateEntry[],
): Promise<StateStore> {
  const backend = {
    invoke: vi.fn((command: string, request: unknown) => {
      if (command === "state_load") {
        return Promise.resolve(
          scope === "app"
            ? { app: stored, spaces: {} }
            : { app: {}, spaces: { [SPACE]: stored } },
        );
      }
      sent.push(...(request as StateEntry[]));
      return Promise.resolve(null);
    }),
    subscribe: vi.fn(),
  } as unknown as Backend;
  return StateStore.load(backend, vi.fn());
}

/** Stored values by key name: the app's, and those of the space the check reads them as. */
export interface KeptValues {
  readonly app: Readonly<Record<string, unknown>>;
  readonly spaces: Readonly<Record<string, unknown>>;
}

/**
 * Holds each stored value to the key declared under its name: it reads to the
 * value it names at the key's version and writes back to the same JSON. Only
 * the keys of the modules the test has imported are declared, so it returns
 * the names of the values that none of them claims.
 */
export async function checkKeptValues(
  fixture: KeptValues,
): Promise<{ unclaimed: string[] }> {
  const values = (["app", "space"] as const).flatMap((scope) =>
    Object.entries(scope === "app" ? fixture.app : fixture.spaces).map(
      ([name, stored]) => ({
        scope,
        name,
        stored: stored as { version: number; value: unknown },
        declared: declaring(scope, name),
      }),
    ),
  );
  for (const { scope, name, stored, declared } of values) {
    if (!declared) continue;
    const key = declared.key(name);
    const where = scope === "app" ? null : SPACE;
    const reading = await storeOf(
      scope,
      { [name]: JSON.stringify(stored) },
      [],
    );
    expect(stored.version, `${name}: the version`).toBe(key.version);
    expect(reading.has(where, key), `${name}: reads`).toBe(true);
    const value = reading.get(where, key);
    expect(value, `${name}: its value`).toEqual(stored.value);

    const sent: StateEntry[] = [];
    const writing = await storeOf(scope, {}, sent);
    writing.set(where, key, value);
    await writing.settled();
    expect(
      sent.map((entry) => JSON.parse(entry.value ?? "null") as unknown),
      `${name}: written back`,
    ).toStrictEqual([stored]);
  }
  return {
    unclaimed: values
      .filter((value) => !value.declared)
      .map((value) => `${value.scope} ${value.name}`),
  };
}

/**
 * Holds the fixture `test/kept/state.json`, one stored value of every key
 * declared at its version ({@link checkKeptValues}), and that no declared key
 * lacks one.
 */
export async function checkKeptState(): Promise<{ unclaimed: string[] }> {
  const values = [
    ...Object.keys(kept.app).map((name) => ["app", name] as const),
    ...Object.keys(kept.spaces).map((name) => ["space", name] as const),
  ];
  const lacking = declaredKeys()
    .filter(
      (declared) =>
        !values.some(([scope, name]) => declaring(scope, name) === declared),
    )
    .map((declared) => `${declared.scope} ${declared.name}`);
  expect(lacking, "keys declared with no stored value in the fixture").toEqual(
    [],
  );
  return checkKeptValues(kept);
}
