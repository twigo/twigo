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
  vi.restoreAllMocks();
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

async function noKeyRuns(workbench: Workbench) {
  expect(document.activeElement).toBe(document.body);
  const execute = vi.spyOn(workbench.commands, "execute");
  for (const [code, key] of [
    ["KeyS", "s"],
    ["KeyJ", "j"],
  ] as const) {
    fireEvent.keyDown(document.body, { code, key });
    await settle(2);
  }
  expect(execute).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(document.body);
}

test("while another app has the focus, an agent's open of a pod in the space whose list has the keys shows the pod and gives it no key: s and j run nothing", async () => {
  const { workbench, grid, open } = await keysInPods();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await open("prod-eu", "twigo://prod-eu/object//v1/pods/default/web-1");
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object//v1/pods/default/web-1",
  );
  expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
  expect(grid.isConnected).toBe(false);
  await noKeyRuns(workbench);
});

test("while another app has the focus, an agent's open in another space shows its list and gives it no key: s and j run nothing", async () => {
  const { workbench, grid, open } = await keysInPods();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await open("staging", "twigo://staging/list/v1/pods");
  expect(workbench.spaces.active?.id).toBe("staging");
  expect(workbench.editors.active).toBe("twigo://staging/list/v1/pods");
  const shown = screen.getByRole("grid", { name: "Pods" });
  expect(shown).not.toBe(grid);
  expect(shown.querySelectorAll("[role=row]").length).toBeGreaterThan(1);
  await noKeyRuns(workbench);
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
