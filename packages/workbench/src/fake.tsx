import { act } from "@testing-library/react";
import {
  createFake,
  createFrames,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { registerCore } from "./core";
import type { Platform } from "./keybindings/chord";
import { Workbench } from "./services";
import { StateStore } from "./state/store";

/**
 * A workbench on the fake backend and the US layout, with the core
 * registered, and its state, catalog and spaces loaded: what the fake does
 * not answer by default, the test scripts before it calls this.
 */
export async function testWorkbench(
  fake: FakeBackend = createFake(),
  platform: Platform = "mac",
): Promise<Workbench> {
  const state = await StateStore.load(fake, () => undefined);
  const workbench = new Workbench(
    fake,
    platform,
    { id: "us", keys: {} },
    state,
    createFrames(),
  );
  registerCore(workbench);
  await act(() =>
    Promise.all([workbench.catalog.watch(), workbench.spaces.load()]),
  );
  return workbench;
}
