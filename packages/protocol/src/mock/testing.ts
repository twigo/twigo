import { onTestFinished } from "vitest";
import type { Frames } from "../frames";
import {
  createMockBackend as create,
  type MockBackend,
  type MockLayout,
  type MockScenario,
} from "./index";
import { Timers } from "./timers";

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

/** Frames for a test on fake or real timers: each passes 16 ms after it is asked, and none is left when the test ends. */
export function createFrames(): Frames {
  const timers = new Timers();
  onTestFinished(() => {
    timers.clear();
  });
  return (run) => {
    timers.later(run, 16);
  };
}

/** Frames a test draws by hand: nothing runs until `draw`, which runs what was asked before it. */
export function drivenFrames(): { frames: Frames; draw: () => void } {
  let asked: (() => void)[] = [];
  return {
    frames: (run) => {
      asked.push(run);
    },
    draw: () => {
      const due = asked;
      asked = [];
      for (const run of due) run();
    },
  };
}
