import { afterEach, beforeEach, expect, test, vi } from "vitest";
import CASES from "../state-cases.json";
import type { IpcError } from "../error";
import { createMockBackend } from "./testing";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

async function settled<T>(pending: Promise<T>): Promise<T> {
  await vi.advanceTimersByTimeAsync(0);
  return pending;
}

test("a state_set stores, takes away and refuses as the shared cases say", async () => {
  const done = [];
  for (const { name, sets } of CASES.cases) {
    const backend = createMockBackend();
    const errors = [];
    for (const { entries } of sets) {
      errors.push(
        await settled(
          backend.invoke("state_set", entries).then(
            () => null,
            (error: unknown) => (error as IpcError).code,
          ),
        ),
      );
    }
    const { app, spaces } = await settled(backend.invoke("state_load", null));
    done.push([
      name,
      errors,
      {
        app,
        spaces: Object.fromEntries(
          Object.entries(spaces).filter(
            ([, values]) => Object.keys(values).length > 0,
          ),
        ),
      },
    ]);
  }
  expect(done).toEqual(
    CASES.cases.map(({ name, sets, stored }) => [
      name,
      sets.map(({ error }) => error),
      stored,
    ]),
  );
});
