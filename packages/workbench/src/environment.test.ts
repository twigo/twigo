import { expect, test, vi } from "vitest";
import type { Backend } from "@twigo/protocol";
import { WORKBENCH_KEYS } from "./contextkey/keys";
import { ContextKeyRegistry } from "./contextkey/registry";
import { ContextKeys } from "./contextkey/service";
import { ShellEnvironmentStatus } from "./environment";

test("a change that arrives before the answer is the newer state", async () => {
  const backend = {
    invoke: vi.fn(),
    subscribe: vi.fn(
      (_command: string, _request: unknown, on: (next: unknown) => void) => {
        on({ state: "resolved" });
        return Promise.resolve({ state: "resolving" });
      },
    ),
  } as unknown as Backend;
  const keys = new ContextKeys(new ContextKeyRegistry(true));
  keys.registry.register(WORKBENCH_KEYS);
  const status = new ShellEnvironmentStatus(backend, keys);
  await status.watch();
  expect(status.current).toEqual({ state: "resolved" });
});
