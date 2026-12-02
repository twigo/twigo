import { act, render, within } from "@testing-library/react";
import { vi } from "vitest";
import type { Backend, ListBatch, RequestOf } from "@twigo/protocol";
import { createMockBackend } from "@twigo/protocol/testing";
import type { withScreenSize } from "@twigo/ui/testing";
import { WorkbenchView, type Workbench } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/testing";
import { registerKube } from "../src/register";
import { tabPaths } from "../src/tabPaths";
import { testSignal } from "./setup";

export async function settle(steps = 6) {
  const signal = testSignal();
  for (let i = 0; i < steps; i++) {
    await act(() => vi.advanceTimersByTimeAsync(50));
    signal?.throwIfAborted();
    act(() => {
      vi.advanceTimersToNextFrame();
    });
  }
}

export async function mountKube(
  backend: Backend = createMockBackend("ready"),
): Promise<Workbench> {
  const signal = testSignal();
  const pending = testWorkbench("ready", backend);
  await vi.advanceTimersByTimeAsync(10);
  signal?.throwIfAborted();
  const workbench = await pending;
  signal?.throwIfAborted();
  registerKube(workbench);
  render(<WorkbenchView workbench={workbench} />);
  await settle();
  return workbench;
}

export async function openList(
  backend: Backend = createMockBackend("ready"),
  uri = "twigo://prod-eu/list/v1/pods",
): Promise<Workbench> {
  const workbench = await mountKube(backend);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle();
  return workbench;
}

export function scriptedBackend() {
  const mock = createMockBackend("ready");
  let send: ((batch: ListBatch) => void) | undefined;
  let view = 0;
  let seq = 0;
  const backend: Backend = {
    invoke: (command, request) => {
      if (command === "list_set_view") {
        view = (request as RequestOf<"list_set_view">).view;
      }
      return command.startsWith("list_")
        ? Promise.resolve(null as never)
        : mock.invoke(command, request);
    },
    subscribe(command, request, onMessage) {
      if (command !== "list_subscribe")
        return mock.subscribe(command, request, onMessage);
      send = onMessage;
      seq = 0;
      return Promise.resolve(1 as never);
    },
  };
  return {
    backend,
    send: (batch: ListBatch) => send?.({ ...batch, seq: ++seq, view }),
  };
}

export const hoverIcons = (row: HTMLElement) =>
  within(row)
    .queryAllByRole("button")
    .map((button) => button.getAttribute("aria-label"))
    .filter((label) => label !== "Row actions" && label !== "Mark row");

export const bareTabPaths = (workbench: Workbench) =>
  tabPaths(workbench, { last: () => undefined });

/**
 * Sizes the hidden copies of a header's stages to `width`, so that each
 * stage has its room: `withScreenSize` makes every element as wide as the
 * screen, and no stage of a line is narrower than the line itself then.
 */
export function narrowHeaderCopies(
  size: ReturnType<typeof withScreenSize>,
  header: ParentNode,
  width = 100,
) {
  for (const copy of header.querySelectorAll("[inert] > [data-stage]"))
    size.resize(copy, width);
}
