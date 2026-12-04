import { act } from "@testing-library/react";
import type { CatalogFailure, StateSnapshot } from "@twigo/protocol";
import {
  ACCESS,
  context,
  createFake,
  createFrames,
  space,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { AgentVariants } from "./agents/variants";
import { registerCore } from "./core";
import type { Platform } from "./keybindings/chord";
import { Workbench } from "./services";
import { StateStore } from "./state/store";

/** A kubeconfig file that exists and cannot be parsed, as the core words it. */
export const BROKEN_FILE: CatalogFailure = {
  source: "~/.kube/broken.yaml",
  error: wire(
    "kubeconfig.unparsable",
    "The file cannot be parsed: expected sequence start at line 7, column 10",
  ),
};

/** A kubeconfig file that exists and cannot be read, as the core words it. */
export const LOCKED_FILE: CatalogFailure = {
  source: "~/.kube/work/locked.yaml",
  error: wire(
    "kubeconfig.unreadable",
    "The file cannot be read: permission denied",
  ),
};

/**
 * The catalog most workbench tests start from: prod-eu (Production, red),
 * staging (Staging, orange) and dev (Development, green) in a space each,
 * and qa, which nobody marked, a context that opens as a space of its own.
 */
export function threeSpaces(fake: FakeBackend = createFake()): FakeBackend {
  fake.contexts(
    context("staging", { color: "orange", access: ACCESS.staging }),
    context("dev", { color: "green" }),
    context("qa", { access: ACCESS.unmarked }),
  );
  fake.reply("spaces_list", [space("prod-eu"), space("staging"), space("dev")]);
  return fake;
}

/** What the webview stored through `state_set`, as the next window's `state_load` reads it. */
export function stored(fake: FakeBackend): StateSnapshot {
  const snapshot: StateSnapshot = { app: {}, spaces: {} };
  for (const { space, key, value } of fake.requests("state_set").flat()) {
    const kept =
      space === null ? snapshot.app : (snapshot.spaces[space] ??= {});
    if (value === null) Reflect.deleteProperty(kept, key);
    else kept[key] = value;
  }
  return snapshot;
}

/**
 * A workbench on the fake backend and the US layout, with the core
 * registered, and its state, catalog and spaces loaded: what the fake does
 * not answer by default, the test scripts before it calls this.
 */
export async function testWorkbench(
  fake: FakeBackend = createFake(),
  platform: Platform = "mac",
  agentVariants?: AgentVariants,
): Promise<Workbench> {
  const state = await StateStore.load(fake, () => undefined);
  const workbench = new Workbench(
    fake,
    platform,
    { id: "us", keys: {} },
    state,
    createFrames(),
    agentVariants,
  );
  registerCore(workbench);
  await act(() =>
    Promise.all([workbench.catalog.watch(), workbench.spaces.load()]),
  );
  return workbench;
}
