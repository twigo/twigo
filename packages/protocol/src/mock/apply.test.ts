import { afterEach, beforeEach, expect, test, vi } from "vitest";
import CASES from "../apply-cases.json";
import type { Backend } from "../backend";
import type { IpcError } from "../error";
import type { ApplyRequest } from "../generated";
import { createMockBackend } from "./testing";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

async function refusal(
  backend: Backend,
  request: ApplyRequest,
): Promise<string | null> {
  const answer = backend.invoke("apply_preview", request);
  const settled = answer.then(
    () => null,
    (error: unknown) => (error as IpcError).code,
  );
  await vi.advanceTimersByTimeAsync(0);
  return settled;
}

test("an edit is refused before the cluster is asked as the shared cases say", async () => {
  const backend = createMockBackend();
  const refused = [];
  for (const { name, opened, edited } of CASES.cases) {
    refused.push([
      name,
      await refusal(backend, {
        space: "prod-eu",
        opened,
        edited,
        force: false,
        drop: [],
      }),
    ]);
  }
  expect(refused).toEqual(CASES.cases.map(({ name, error }) => [name, error]));
});
