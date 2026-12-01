import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Backend } from "@twigo/protocol";
import { createMockBackend } from "@twigo/protocol/testing";
import { mountKube, openList, settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const tree = () => screen.getByRole("tree", { name: "Resources" });
const item = (name: string | RegExp) =>
  within(tree()).getByRole("treeitem", { name });
const focused = () => {
  const id = tree().getAttribute("aria-activedescendant");
  return id === null ? undefined : document.getElementById(id)?.textContent;
};
const press = (code: string) => {
  fireEvent.keyDown(tree(), { code, key: code });
};

test("the list keys move through the tree, left and right close and open sections, Enter opens a kind", async () => {
  const workbench = await mountKube();
  tree().focus();
  expect(focused()).toBe("Workloads");

  press("ArrowDown");
  expect(focused()).toBe("Pods");
  press("Enter");
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");

  press("ArrowLeft");
  expect(focused()).toBe("Workloads");
  press("ArrowLeft");
  expect(item("Workloads").getAttribute("aria-expanded")).toBe("false");
  press("KeyJ");
  expect(focused()).toBe("Config");
  press("ArrowRight");
  expect(item("Config").getAttribute("aria-expanded")).toBe("true");
  press("ArrowRight");
  expect(focused()).toBe("Config Maps");
  press("End");
  expect(focused()).toBe("Helm");
});

test("a kind opened from the tree leaves the focus in the tree, whose keys go on", async () => {
  const workbench = await mountKube();
  tree().focus();
  press("ArrowDown");
  press("Enter");
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");
  expect(document.activeElement).toBe(tree());
  fireEvent.doubleClick(item("Deployments"));
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  expect(document.activeElement).toBe(tree());
});

test("open sections are kept per space, across switches and windows", async () => {
  const backend = createMockBackend("ready");
  const workbench = await mountKube(backend);
  fireEvent.click(item("Config"));
  expect(item("Config").getAttribute("aria-expanded")).toBe("true");

  act(() => {
    workbench.spaces.select("staging");
  });
  await settle();
  expect(item("Config").getAttribute("aria-expanded")).toBe("false");
  expect(item("Workloads").getAttribute("aria-expanded")).toBe("true");

  act(() => {
    workbench.spaces.select("prod-eu");
  });
  await settle();
  expect(item("Config").getAttribute("aria-expanded")).toBe("true");

  cleanup();
  await mountKube(backend);
  expect(item("Config").getAttribute("aria-expanded")).toBe("true");
});

const errorDot = (row: HTMLElement) => row.querySelector(".bg-error");
const healthButton = (name: string) =>
  within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
    "button",
    { name: new RegExp(`^${name}`) },
  );

test("a kind whose list is open shows every row it has, and an error dot while some fail", async () => {
  const workbench = await mountKube();
  expect(item("Pods").textContent).toBe("Pods");
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  expect(item(/^Pods/).textContent).toBe("Pods5,000");
  expect(errorDot(item(/^Pods/))).not.toBeNull();

  fireEvent.click(healthButton("Failing"));
  await settle();
  expect(item(/^Pods/).textContent).toBe("Pods5,000");

  fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
    target: { value: "Running" },
  });
  await settle();
  expect(item(/^Pods/).textContent).toMatch(/^Pods[\d,]+$/);
  expect(item(/^Pods/).textContent).not.toBe("Pods5,000");
  expect(errorDot(item(/^Pods/))).toBeNull();
});

test("a pinned list shows the rows its filters keep", async () => {
  const workbench = await openList(
    createMockBackend("ready"),
    "twigo://prod-eu/list/v1/pods?h=error",
  );
  fireEvent.click(screen.getByRole("button", { name: "Pin to the explorer" }));
  await settle(1);
  const failing = screen
    .getAllByRole("button", { name: /^[\d,]+ failing$/ })[0]
    ?.textContent.split(" ")[0];
  expect(failing).toMatch(/^[\d,]+$/);
  const pinned = item(/^PodsFailing/);
  expect(pinned.textContent).toBe(`PodsFailing${failing ?? ""}`);
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods?h=error");
});

test("a kind whose open list shows no rows counts nothing", async () => {
  await openList(createMockBackend("forbidden"));
  expect(screen.getByText("Access denied")).toBeTruthy();
  expect(item(/^Pods/).textContent).toBe("Pods");
});

test("a failed discovery says why in place of the tree", async () => {
  const mock = createMockBackend("ready");
  const backend: Backend = {
    invoke: (command, request) => mock.invoke(command, request),
    subscribe(command, request, onMessage) {
      if (command !== "resources_watch")
        return mock.subscribe(command, request, onMessage);
      setTimeout(() => {
        (onMessage as (message: unknown) => void)({
          state: "failed",
          error: {
            code: "connect.other",
            kind: "unavailable",
            message: "no route to the cluster",
          },
        });
      }, 0);
      return Promise.resolve(null as never);
    },
  };
  await mountKube(backend);
  const sideBar = screen.getByRole("region", { name: "Primary Side Bar" });
  expect(within(sideBar).getByText("no route to the cluster")).toBeTruthy();
  expect(screen.queryByRole("tree", { name: "Resources" })).toBeNull();
});
