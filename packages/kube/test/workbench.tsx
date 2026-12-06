import { act, within } from "@testing-library/react";
import { expect, vi } from "vitest";
import type { withScreenSize } from "@twigo/ui/testing";
import type { Workbench } from "@twigo/workbench";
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

export function expectButtons(
  container: HTMLElement,
  names: readonly string[],
) {
  expect(within(container).getAllByRole("button")).toEqual(
    names.map((name) => within(container).getByRole("button", { name })),
  );
}

export const hoverIcons = (row: HTMLElement) =>
  within(row)
    .queryAllByRole("button")
    .map((button) => button.getAttribute("aria-label"))
    .filter((label) => label !== "Row actions" && label !== "Mark row");

export const bareTabPaths = (workbench: Workbench) =>
  tabPaths(workbench, { last: () => undefined }, { proposal: () => undefined });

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
