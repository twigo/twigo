import { onTestFinished } from "vitest";
import {
  createMockBackend as create,
  type MockBackend,
  type MockLayout,
  type MockScenario,
} from "./index";

export * from "./index";

/** `createMockBackend` for a test: the mock is disposed when the test ends, after its own hooks have run. */
export function createMockBackend(
  scenario?: MockScenario,
  layout?: MockLayout,
  changesPerSecond?: number,
): MockBackend {
  const backend = create(scenario, layout, changesPerSecond);
  onTestFinished(() => {
    backend.dispose();
  });
  return backend;
}
