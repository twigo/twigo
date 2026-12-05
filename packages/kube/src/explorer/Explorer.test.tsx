import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { context, createFake, listBatch, wire } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { restarted, serving } from "../../test/cluster";
import { mountKube, openList } from "../../test/fake";
import { settle } from "../../test/workbench";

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
  const workbench = await mountKube(serving(createFake()));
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
  const workbench = await mountKube(serving(createFake()));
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
  const fake = serving(createFake());
  fake.contexts(context("staging"));
  const workbench = await mountKube(fake);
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
  await mountKube(restarted(fake));
  expect(item("Config").getAttribute("aria-expanded")).toBe("true");
});

const errorDot = (row: HTMLElement) => row.querySelector(".bg-error");
const healthButton = (name: string) =>
  within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
    "button",
    { name: new RegExp(`^${name}`) },
  );

test("a kind whose list is open shows every row it has, and an error dot while some fail", async () => {
  const fake = serving(createFake());
  const workbench = await mountKube(fake);
  expect(item("Pods").textContent).toBe("Pods");
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  const pods = fake.stream("list_subscribe");
  expect(item(/^Pods/).textContent).toBe("Pods5,000");
  expect(errorDot(item(/^Pods/))).not.toBeNull();

  fireEvent.click(healthButton("Failing"));
  await settle();
  pods.push(listBatch({ total: 240 }));
  await settle();
  expect(item(/^Pods/).textContent).toBe("Pods5,000");

  fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
    target: { value: "Running" },
  });
  await settle();
  pods.push(
    listBatch({ total: 4700, counts: [{ value: "Running", count: 4700 }] }),
  );
  await settle();
  expect(item(/^Pods/).textContent).toBe("Pods4,700");
  expect(errorDot(item(/^Pods/))).toBeNull();
});

test("a pinned list shows the rows its filters keep", async () => {
  const fake = serving(createFake());
  const workbench = await openList(
    fake,
    "twigo://prod-eu/list/v1/pods?h=error",
  );
  fake.stream("list_subscribe").push(listBatch({ total: 240 }));
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Pin to the explorer" }));
  await settle(1);
  const failing = screen
    .getAllByRole("button", { name: /^[\d,]+ failing$/ })[0]
    ?.textContent.split(" ")[0];
  expect(failing).toBe("240");
  const pinned = item(/^PodsFailing/);
  expect(pinned.textContent).toBe("PodsFailing240");
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods?h=error");
});

test("an unfiltered list pinned is one row beside its kind's own, both active while it is, and unpinning removes it", async () => {
  const workbench = await openList(serving(createFake()));
  const errors = vi.spyOn(console, "error");
  const podsRows = () =>
    within(tree()).queryAllByRole("treeitem", { name: /^Pods/ });
  const pin = (name: string) => {
    fireEvent.click(screen.getByRole("button", { name }));
  };
  expect(podsRows()).toHaveLength(1);

  for (let round = 0; round < 2; round++) {
    pin("Pin to the explorer");
    await settle(1);
    expect(podsRows().map((row) => row.getAttribute("aria-selected"))).toEqual([
      "true",
      "true",
    ]);
    pin("Unpin from the explorer");
    await settle(1);
    expect(podsRows()).toHaveLength(1);
  }
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");
  expect(errors).not.toHaveBeenCalled();
});

test("a kind whose open list shows no rows counts nothing", async () => {
  const fake = serving(createFake());
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(
        listBatch({
          status: { state: "forbidden", verb: "list", resource: "pods" },
        }),
      );
    });
    return 1;
  });
  await openList(fake);
  expect(screen.getByText("Access denied")).toBeTruthy();
  expect(item(/^Pods/).textContent).toBe("Pods");
});

test("a failed discovery says why in place of the tree", async () => {
  const fake = createFake();
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({
      state: "failed",
      error: wire("connect.other", "no route to the cluster"),
    });
    return null;
  });
  await mountKube(fake);
  const sideBar = screen.getByRole("region", { name: "Primary Side Bar" });
  expect(within(sideBar).getByText("no route to the cluster")).toBeTruthy();
  expect(screen.queryByRole("tree", { name: "Resources" })).toBeNull();
});
