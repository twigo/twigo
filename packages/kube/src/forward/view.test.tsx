import {
  act,
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Forward } from "@twigo/protocol";
import { context, createFake } from "@twigo/protocol/testing";
import { mountKube } from "../../test/fake";
import {
  forward,
  forwarding,
  refused,
  restored,
  SERVICES,
} from "../../test/forward";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { forwardsUri, forwardUri } from "../uri";

withScreenSize(1400);

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const PAGE = forwardsUri({ space: "prod-eu" });

async function mounted(initial: readonly Forward[] = restored()) {
  const fake = createFake();
  fake.contexts(context("qa"));
  const core = forwarding(fake, initial);
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(PAGE);
  });
  await settle(6);
  return {
    workbench,
    fake,
    core,
    calls: (command: "forward_remove" | "forward_stop"): unknown[] => [
      ...fake.requests(command),
    ],
  };
}

const gateway = (rest: Partial<Forward> = {}) =>
  forward({
    target: {
      space: "prod-eu",
      gvr: SERVICES,
      namespace: "payments",
      name: "payments-gateway",
    },
    ...rest,
  });

const resumed = (core: ReturnType<typeof forwarding>) => {
  const stopped = core.get(2);
  if (!stopped) throw new Error("no forward 2");
  core.told({
    ...stopped,
    addresses: ["127.0.0.1", "::1"],
    state: { state: "ready" },
    pod: "payments-gateway-6d8b9c7f5-4tkzn",
    podPort: 9090,
  });
};

const grid = () => screen.getByRole("grid", { name: "Port forwards" });
const rows = () => within(grid()).getAllByRole("row").slice(1);
const cells = (row: HTMLElement | undefined) =>
  row
    ? within(row)
        .getAllByRole("gridcell")
        .slice(0, 5)
        .map((cell) => cell.textContent.trim())
    : [];
const dot = (row: HTMLElement | undefined) =>
  row?.querySelector(".rounded-full");
const stateWords = (row: HTMLElement | undefined) =>
  dot(row)?.nextElementSibling?.textContent;
const press = (code: string, init: KeyboardEventInit = {}) => {
  fireEvent.keyDown(grid(), { code, key: code, ...init });
};
const focusGrid = () => {
  act(() => {
    grid().focus();
  });
};
const stop = () =>
  screen.queryByRole("button", { name: "Stop All Port Forwards" });
const stopAll = (): HTMLElement => {
  const button = stop();
  if (!button) throw new Error("no Stop All");
  return button;
};
const row = (n: number): HTMLElement => {
  const found = rows()[n];
  if (!found) throw new Error(`no row ${String(n)}`);
  return found;
};

/** Moves the cursor to the nth row by the keyboard, which selects without opening. */
async function select(n: number) {
  focusGrid();
  for (let i = 0; i <= n; i++) press("ArrowDown", { key: "ArrowDown" });
  await settle(4);
}

test("the page lists the space's forwards as a table, under its column titles", async () => {
  await mounted();
  expect(
    within(grid())
      .getAllByRole("columnheader")
      .map((header) => header.textContent)
      .filter((title) => title !== ""),
  ).toEqual(["Name", "Namespace", "Port", "On this machine", "Status"]);
  expect(rows().map(cells)).toEqual([
    ["payments-api", "payments", "http 8080", "localhost:8081", "Restored"],
    [
      "payments-gateway",
      "payments",
      "metrics 9090",
      "localhost:9090",
      "Stopped",
    ],
    [
      "payments-legacy",
      "payments",
      "http 8080",
      "localhost:8082",
      "Failed Deployment payments-legacy is gone · target.gone",
    ],
  ]);
});

test("a tooltip goes as the pointer leaves its cell, so that the rows it lies over keep their clicks", async () => {
  await mounted();
  vi.useRealTimers();
  const name = within(grid()).getByText("payments-api");
  fireEvent.pointerMove(name, { pointerType: "mouse" });
  await screen.findByRole("tooltip");
  fireEvent.pointerLeave(name.parentElement ?? name, { pointerType: "mouse" });
  await waitFor(() => {
    expect(screen.queryByRole("tooltip")).toBeNull();
  });
});

test("a cut name, a cut port and a cut state say the whole of themselves in their tooltips, the state its pod too", async () => {
  const { core } = await mounted();
  resumed(core);
  await settle(2);
  const says = (text: string) => {
    const part = within(grid()).getByText(text);
    fireEvent.focus(part);
    const [tooltip] = screen
      .getByRole("tooltip")
      .querySelectorAll(":scope > *");
    const lines = tooltip?.parentElement?.children ?? [];
    const said = [...lines].map((line) => line.textContent);
    fireEvent.blur(part);
    return said;
  };
  expect(says("payments-gateway")).toEqual([
    "Service payments-gateway",
    "in payments",
  ]);
  expect(says("metrics 9090")).toEqual(["metrics 9090"]);
  expect(says("Ready")).toEqual([
    "Ready",
    "Pod payments-gateway-6d8b9c7f5-4tkzn",
  ]);
  expect(says("Failed")).toEqual([
    "Failed",
    "Deployment payments-legacy is gone · target.gone",
  ]);
});

test("a row's icon is named by the kind of its target", async () => {
  await mounted();
  within(row(1)).getByRole("img", { name: "Service" });
  within(row(2)).getByRole("img", { name: "Deployment" });
});

test("the dot keeps the state's tone, and pulses while the state is in flight", async () => {
  const { core } = await mounted();
  vi.setTimerTickMode("manual");
  const tones = () => rows().map((row) => dot(row)?.className ?? "");
  expect(tones()[0]).toContain("bg-quiet");
  expect(tones()[2]).toContain("bg-error");
  expect(tones()[2]).not.toContain("animate-pulse");

  const starting = core.told(
    gateway({
      id: 4,
      port: 80,
      local: 8080,
      state: { state: "starting" },
      pod: null,
      podPort: null,
    }),
  );
  await settle(2);
  expect(stateWords(row(3))).toBe("Starting");
  expect(tones()[3]).toContain("animate-pulse");

  core.told({ ...starting, state: { state: "ready" } });
  await settle(2);
  expect(stateWords(row(3))).toBe("Ready");
  expect(tones()[3]).toContain("bg-ok");
  expect(tones()[3]).not.toContain("animate-pulse");
});

test("a stopped forward's dot is a ring in the list and in its tab, and a restored one's is filled in both", async () => {
  const { workbench } = await mounted();
  const shape = (dot: Element | null | undefined) =>
    dot?.className.includes("inset_0_0_0_1.5px_var(--quiet)")
      ? "ring"
      : dot?.className.includes("bg-quiet")
        ? "filled"
        : "other";
  expect(rows().map((row) => shape(dot(row)))).toEqual([
    "filled",
    "ring",
    "other",
  ]);
  const tabDots = async (id: number) => {
    act(() => {
      workbench.editors.open(forwardUri({ space: "prod-eu", id }));
    });
    await settle(6);
    return [
      ...document.querySelectorAll(".inline-flex.gap-1\\.5 > .rounded-full"),
    ]
      .filter((found) => found.closest('[role="grid"]') === null)
      .map(shape);
  };
  expect(await tabDots(1)).toEqual(["filled", "filled"]);
  expect(await tabDots(2)).toEqual(["ring", "ring"]);
});

test("a failed row carries its tone, and a ready one has none", async () => {
  const { core } = await mounted();
  resumed(core);
  await settle(2);
  const [, ready, failed] = rows();
  expect(failed?.getAttribute("data-tone")).toBe("error");
  expect(ready?.hasAttribute("data-tone")).toBe(false);
});

test("with no forwards the page says how to start one", async () => {
  await mounted([]);
  screen.getByText("No port forwards in prod-eu");
  screen.getByText(/press f to forward a port of it to this machine/);
  expect(stop()).toBeNull();
});

const selectedRows = () =>
  rows().flatMap((row, n) =>
    row.getAttribute("aria-selected") === "true" ? [n] : [],
  );
const tabs = () =>
  [...document.querySelectorAll<HTMLElement>(".twigo-tab-title")].map(
    (title) => [title.textContent.trim(), title.dataset.preview] as const,
  );
const doubleClick = (row: HTMLElement) => {
  fireEvent.mouseDown(row, { detail: 1 });
  fireEvent.click(row, { detail: 1 });
  fireEvent.mouseDown(row, { detail: 2 });
  fireEvent.click(row, { detail: 2 });
  fireEvent.doubleClick(row, { detail: 2 });
};

test("a click selects a row and leaves the page where it is", async () => {
  const { workbench } = await mounted();
  fireEvent.click(row(2));
  await settle(6);
  expect(selectedRows()).toEqual([2]);
  expect(workbench.editors.active).toBe(PAGE);
});

test.each(["a double click", "Enter", "the row's menu"])(
  "%s opens the forward's tab as a tab of its own, and the page stays",
  async (way) => {
    const { workbench } = await mounted();
    act(() => {
      workbench.editors.close(PAGE);
    });
    act(() => {
      workbench.editors.open(PAGE, { preview: true });
    });
    await settle(6);
    if (way === "a double click") {
      doubleClick(row(1));
    } else if (way === "Enter") {
      await select(1);
      press("Enter");
    } else {
      fireEvent.contextMenu(row(1));
      await settle(4);
      const open = within(screen.getByRole("menu")).getByRole("menuitem", {
        name: /^Open/,
      });
      expect(open.getAttribute("aria-disabled")).not.toBe("true");
      fireEvent.click(open);
    }
    await settle(6);
    expect(workbench.editors.active).toBe(
      forwardUri({ space: "prod-eu", id: 2 }),
    );
    expect(tabs()).toEqual(
      expect.arrayContaining([
        ["Port forwards", "false"],
        ["payments-gateway:metrics → 9090", "false"],
      ]),
    );
  },
);

test("⌘C copies the selected forward's address, and ⌫ and Delete remove it", async () => {
  const { calls, core } = await mounted();
  const write = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: write },
  });
  await select(0);
  press("KeyC", { key: "c", metaKey: true });
  await settle(4);
  expect(write).toHaveBeenCalledWith("localhost:8081");

  press("Backspace");
  await settle(6);
  expect(calls("forward_remove")).toEqual([1]);
  core.removed(1);
  await settle(6);
  expect(rows().map(stateWords)).toEqual(["Stopped", "Failed"]);

  press("Delete");
  await settle(6);
  expect(calls("forward_remove")).toEqual([1, 2]);
});

test("a removal at the end of the list leaves the cursor on the row before it, and one in the middle on the row after", async () => {
  const { calls, core } = await mounted();
  await select(2);
  press("Backspace");
  await settle(6);
  core.removed(3);
  await settle(6);
  expect(rows().map(stateWords)).toEqual(["Restored", "Stopped"]);
  expect(selectedRows()).toEqual([1]);
  cleanup();

  const middle = await mounted();
  await select(1);
  press("Backspace");
  await settle(6);
  expect(middle.calls("forward_remove")).toEqual([2]);
  middle.core.removed(2);
  await settle(6);
  expect(rows().map(stateWords)).toEqual(["Restored", "Failed"]);
  expect(selectedRows()).toEqual([1]);
  expect(calls("forward_remove")).toEqual([3]);
});

test("a forward removed elsewhere that the list has not selected leaves the cursor on its row", async () => {
  const { core } = await mounted();
  await select(2);
  expect(selectedRows()).toEqual([2]);
  core.removed(1);
  await settle(4);
  expect(rows().map(stateWords)).toEqual(["Stopped", "Failed"]);
  expect(selectedRows()).toEqual([1]);
});

test("Stop all leaves the focus in the list, where the keys of the list go on working", async () => {
  const { calls, core } = await mounted();
  await select(0);
  act(() => {
    stopAll().focus();
  });
  expect(document.activeElement).toBe(stopAll());
  fireEvent.click(stopAll());
  await settle(6);
  expect(calls("forward_stop")).toEqual([1, 3]);
  core.stop(1);
  core.stop(3);
  await settle(6);
  expect(stop()).toBeNull();
  expect(document.activeElement).toBe(grid());
  expect(selectedRows()).toEqual([0]);

  press("Backspace");
  await settle(6);
  expect(calls("forward_remove")).toEqual([1]);
});

test("Stop all run from the command palette leaves the focus where the palette gives it back", async () => {
  const { workbench, calls } = await mounted();
  const elsewhere = document.body.appendChild(document.createElement("button"));
  act(() => {
    elsewhere.focus();
  });
  act(() => {
    workbench.quickAccess.show(">Stop All Port");
  });
  await settle(4);
  fireEvent.keyDown(screen.getByRole("combobox"), {
    key: "Enter",
    code: "Enter",
  });
  await settle(6);
  expect(calls("forward_stop")).toEqual([1, 3]);
  expect(document.activeElement).toBe(elsewhere);
  elsewhere.remove();
});

test("the keys of the list do nothing without a selected row, or once the focus has left the list", async () => {
  const { calls } = await mounted();
  focusGrid();
  press("Backspace");
  press("Delete");
  await settle(4);
  expect(calls("forward_remove")).toEqual([]);

  await select(0);
  act(() => {
    document.body.focus();
  });
  fireEvent.keyDown(document.body, { code: "Backspace", key: "Backspace" });
  fireEvent.keyDown(document.body, { code: "Delete", key: "Delete" });
  await settle(4);
  expect(calls("forward_remove")).toEqual([]);
});

test("the first right click on a row opens its menu, which carries the tab's actions for its state", async () => {
  await mounted();
  const menuOf = async (n: number) => {
    fireEvent.contextMenu(row(n));
    await settle(4);
    const items = within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((item) => item.querySelector("span")?.textContent);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await settle(4);
    return items;
  };
  expect(await menuOf(0)).toEqual([
    "Open",
    "Open in Browser",
    "Copy Address",
    "Stop",
    "Change Local Port…",
    "Remove",
  ]);
  expect(await menuOf(1)).toEqual([
    "Open",
    "Copy Address",
    "Start",
    "Change Local Port…",
    "Remove",
  ]);
  expect(await menuOf(2)).toEqual([
    "Open",
    "Copy Address",
    "Stop",
    "Start",
    "Change Local Port…",
    "Remove",
  ]);
});

const qa = () => forward({ id: 4, local: 8099, port: 80, portName: "http" });

test("Stop all leaves the forwards of other spaces running", async () => {
  const { core, calls } = await mounted();
  core.told(qa());
  await settle(4);
  fireEvent.click(stopAll());
  await settle(6);
  expect(calls("forward_stop")).toEqual([1, 3]);
});

test("forwards of other spaces are not listed: one told in another space while this one is active adds no row, and shows alone in its own", async () => {
  const { workbench, core } = await mounted();
  expect(rows().map(stateWords)).toEqual(["Restored", "Stopped", "Failed"]);
  core.told(qa());
  await settle(4);
  expect(rows().map((row) => cells(row)[0])).toEqual([
    "payments-api",
    "payments-gateway",
    "payments-legacy",
  ]);

  await act(() => workbench.spaces.open("qa"));
  act(() => {
    workbench.spaces.select("qa");
  });
  await settle(6);
  act(() => {
    workbench.editors.open(forwardsUri({ space: "qa" }));
  });
  await settle(6);
  expect(rows().map((row) => cells(row).slice(0, 4))).toEqual([
    ["auth-api", "auth", "http 80", "localhost:8099"],
  ]);
});

test("a row's menu shows the keys that do the same", async () => {
  await mounted();
  await select(0);
  fireEvent.contextMenu(row(0));
  await settle(4);
  expect(
    screen.getByRole("menuitem", { name: /^Copy Address/ }).textContent,
  ).toContain("⌘C");
  expect(
    screen.getByRole("menuitem", { name: /^Remove/ }).textContent,
  ).toContain("⌫");
});

test("a forward that the mode refuses is a row in the warning tone that says the mode", async () => {
  const { core } = await mounted([]);
  core.told(
    gateway({
      port: 80,
      local: 8080,
      state: { state: "failed", error: refused("prod-eu", "payments") },
    }),
  );
  await settle(2);
  expect(stateWords(row(0))).toBe("Read-only");
  expect(row(0).getAttribute("data-tone")).toBe("warn");
});
