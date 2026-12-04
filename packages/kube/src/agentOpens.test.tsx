import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { context, createFake, space } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import type { Workbench } from "@twigo/workbench";
import { tabsIn } from "@twigo/workbench/testing";
import { serving } from "../test/cluster";
import { openList } from "../test/fake";
import { settle } from "../test/workbench";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

async function keysInPods() {
  const fake = serving(createFake());
  fake.contexts(context("staging"));
  const workbench = await openList(fake);
  await act(() => workbench.agents.watch());
  const grid = screen.getByRole("grid", { name: "Pods" });
  act(() => {
    grid.focus();
  });
  const open = async (id: string, address: string) => {
    act(() => {
      fake.stream("agents_watch").push({
        event: "open",
        space: space(id),
        address,
        label: "Claude Code",
      });
    });
    await settle(4);
  };
  return { workbench, grid, open };
}

async function keysStayIn(workbench: Workbench, grid: HTMLElement) {
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");
  expect(document.activeElement).toBe(grid);
  const execute = vi.spyOn(workbench.commands, "execute");
  fireEvent.keyDown(document.activeElement ?? document.body, {
    code: "KeyJ",
    key: "j",
  });
  await settle(2);
  expect(execute).toHaveBeenCalledWith(
    "list.focusDown",
    expect.anything(),
    undefined,
  );
  expect(grid.querySelectorAll("[role=row][aria-selected=true]")).toHaveLength(
    1,
  );
}

test("an agent's open of a pod in the space whose list has the keys leaves the list in front with the keys, and the next key moves its row", async () => {
  const { workbench, grid, open } = await keysInPods();
  await open("prod-eu", "twigo://prod-eu/object//v1/pods/default/web-1");
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/list/v1/pods",
    "twigo://prod-eu/object//v1/pods/default/web-1",
  ]);
  await keysStayIn(workbench, grid);
});

test("an agent's open in another space leaves the space, the list and the keys as they were, and the next key moves the list's row", async () => {
  const { workbench, grid, open } = await keysInPods();
  await open("staging", "twigo://staging/list/v1/pods");
  await keysStayIn(workbench, grid);
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle();
  expect(tabsIn("editor")).toEqual(["twigo://staging/list/v1/pods"]);
});
