import { onTestFinished } from "vitest";
import type { Frames } from "../frames";
import { Timers } from "./timers";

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
