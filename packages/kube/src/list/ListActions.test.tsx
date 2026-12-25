import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Parts } from "@twigo/protocol";
import {
  createFake,
  listBatch,
  POD_COLUMNS,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { stripKept } from "@twigo/workbench";
import { answering, listed, serving } from "../../test/cluster";
import { openList as openOn } from "../../test/fake";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

const layout = withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
});

const openList = (fake: FakeBackend = serving(createFake()), uri?: string) =>
  openOn(fake, uri);

const NOTHING = listBatch({
  total: 0,
  columns: [...POD_COLUMNS],
  window: { start: 0, items: [] },
  runs: [],
  counts: [],
});

const strip = () => {
  const found = document.querySelector<HTMLElement>(
    ".dv-tabs-and-actions-container",
  );
  if (!found) throw new Error("no strip");
  return found;
};
const grid = () => screen.getByRole("grid");
const actions = () => {
  const pin = screen.getByRole("button", { name: /to the side bar$/ });
  if (!pin.parentElement) throw new Error("no actions");
  return pin.parentElement;
};

const stageOf = (root: HTMLElement) =>
  [
    root.querySelector("kbd") === null,
    !root.textContent.includes("Group"),
    root.querySelector('input[aria-label="Filter rows"]') === null,
    root.querySelector('[role="group"][aria-label="Rows by health"]') === null,
  ].filter(Boolean).length;

const TAKES = [700, 660, 600, 440, 330];

function laidOut(narrowed: (row: HTMLElement) => number = () => 0) {
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this ===
        screen.queryByRole("button", { name: /to the side bar$/ })
          ?.parentElement
        ? (TAKES[stageOf(this)] ?? 0) - narrowed(this)
        : 0;
    },
  });
}

const typed = () =>
  document
    .querySelector<HTMLInputElement>('input[aria-label="Filter rows"]')
    ?.value.toString() ?? "";

const withRoom = (room: number) => {
  layout.resize(strip(), room + 80);
};

const counted = (row: HTMLElement) =>
  [...row.querySelectorAll<HTMLElement>("span.tabular-nums")].reduce(
    (sum, count) =>
      sum +
      7 *
        Math.max(count.textContent.length, count.dataset.reserve?.length ?? 0),
    0,
  );

test("the actions give up one thing at a time as the strip narrows: the key hint, the Group label, the filter field, the health filter", async () => {
  laidOut();
  await openList();
  expect(stageOf(actions())).toBe(0);
  const seen: number[] = [];
  for (const room of [900, 700, 699, 660, 659, 600, 599, 440, 439, 330, 100]) {
    withRoom(room);
    seen.push(stageOf(actions()));
  }
  expect(seen).toEqual([0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4]);
  expect(
    screen.getByRole("button", { name: "Rows by health: All 5,000" }),
  ).toBeTruthy();
  expect(screen.getByRole("button", { name: "Filter rows" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Group rows" })).toBeTruthy();
});

const isDot = (notes: Element) => notes.querySelector("[role=img]") !== null;

/** The stage of the actions, of a list with these parts, and how it says what it says of itself, at each room in turn. */
async function saying(parts: Parts, rooms: readonly number[]) {
  const isNotes = (element: Element) =>
    element.parentElement?.hasAttribute("inert") === true ||
    element.nextElementSibling?.hasAttribute("inert") === true;
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement): number {
      if (isNotes(this)) return isDot(this) ? 50 : 200;
      const [notes] = this.children;
      return notes && isNotes(notes)
        ? (TAKES[stageOf(this)] ?? 0) + 8 + (isDot(notes) ? 50 : 200)
        : 0;
    },
  });
  await openOn(
    answering(serving(createFake()), (query) => ({ ...listed(query), parts })),
  );
  return rooms.map((room) => {
    withRoom(room);
    const [notes] = actions().children;
    return [stageOf(actions()), notes && isDot(notes) ? "dot" : "words"];
  });
}

test("what a list says of itself folds to a dot before the filter gives up its field, and has its words back with the room", async () => {
  expect(
    await saying(
      { count: 1, omitted: 11, unready: [] },
      [908, 907, 867, 807, 657, 497, 658, 808, 908],
    ),
  ).toEqual([
    [0, "words"],
    [1, "words"],
    [2, "words"],
    [2, "dot"],
    [3, "dot"],
    [4, "dot"],
    [2, "dot"],
    [2, "words"],
    [0, "words"],
  ]);
});

test("what is wrong with a list keeps its words until the filter has given up its field", async () => {
  const refused: Parts = {
    count: 3,
    omitted: 0,
    unready: [
      {
        part: { kind: "namespace", name: "auth" },
        state: { state: "forbidden", verb: "watch", resource: "pods" },
        shown: false,
      },
    ],
  };
  expect(await saying(refused, [808, 807, 648, 647, 497, 648, 808])).toEqual([
    [2, "words"],
    [3, "words"],
    [3, "words"],
    [3, "dot"],
    [4, "dot"],
    [3, "words"],
    [2, "words"],
  ]);
});

test("a strip that widens again brings the actions back in the order they went", async () => {
  laidOut();
  await openList();
  const rooms = [900, 650, 500, 400, 200];
  const narrowing = rooms.map((room) => {
    withRoom(room);
    return stageOf(actions());
  });
  expect(narrowing).toEqual([0, 2, 3, 4, 4]);
  const widening = [...rooms].reverse().map((room) => {
    withRoom(room);
    return stageOf(actions());
  });
  expect(widening.reverse()).toEqual(narrowing);
});

test("the filter that became an icon opens its field, which keeps its text, and / opens it too", async () => {
  laidOut();
  await openList();
  withRoom(500);
  expect(screen.queryByRole("textbox", { name: "Filter rows" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Filter rows" }));
  await settle(1);
  const field = screen.getByRole("textbox", { name: "Filter rows" });
  fireEvent.change(field, { target: { value: "CrashLoop" } });
  await settle();
  fireEvent.keyDown(field, { key: "Enter" });
  await settle(1);
  expect(screen.queryByRole("textbox", { name: "Filter rows" })).toBeNull();
  expect(
    screen
      .getByRole("button", { name: "Filter rows" })
      .className.includes("bg-row-active"),
  ).toBe(true);

  act(() => {
    grid().focus();
  });
  fireEvent.keyDown(grid(), { code: "Slash", key: "Slash" });
  await settle(1);
  expect(
    screen.getByRole<HTMLInputElement>("textbox", { name: "Filter rows" })
      .value,
  ).toBe("CrashLoop");
});

test("the health filter that became a choice names the one it is on and picks another", async () => {
  laidOut();
  await openList();
  withRoom(200);
  const trigger = screen.getByRole("button", {
    name: "Rows by health: All 5,000",
  });
  expect(trigger.textContent).toBe("All 5,000");
  fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole("menuitem", { name: /^Failing / }));
  await settle();
  expect(
    screen.getByRole("button", { name: /^Rows by health: Failing \d/ }),
  ).toBeTruthy();
});

/** Docks the details of the first row beside a list `width` px wide, in a window 1,280 px wide. */
async function docked(width: number) {
  fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
  await settle(1);
  const column = grid().parentElement;
  if (!column) throw new Error("no list column");
  layout.resize(column, width);
  await settle(1);
  return column;
}

test("details docked beside the list take their width from the room, and the actions end at the list's edge", async () => {
  laidOut();
  await openList();
  withRoom(1200);
  expect(stageOf(actions())).toBe(0);
  expect(actions().style.marginRight).toBe("0px");
  const column = await docked(650);
  expect(actions().style.marginRight).toBe("630px");
  expect(stageOf(actions())).toBe(3);
  expect(column.style.minWidth).toBe(
    `${String(stripKept(true) + (TAKES[4] ?? 0))}px`,
  );
  fireEvent.click(screen.getByRole("button", { name: "Close details" }));
  await settle(1);
  expect(column.style.minWidth).toBe("");
  layout.resize(column, 1280);
  await settle(1);
  expect(actions().style.marginRight).toBe("0px");
  expect(stageOf(actions())).toBe(0);
});

test("in a strip too narrow for the actions to end at the list's edge they stay at its end, over the details, and take its room", async () => {
  laidOut();
  await openList();
  withRoom(600);
  const stage = stageOf(actions());
  await docked(810);
  expect(actions().style.marginRight).toBe("0px");
  expect(stageOf(actions())).toBe(stage);
});

test("the least a list keeps beside docked details is known as they first dock, though its actions never had to give way", async () => {
  laidOut();
  await openList();
  withRoom(900);
  expect(stageOf(actions())).toBe(0);
  fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
  await settle(1);
  expect(grid().parentElement?.style.minWidth).toBe(
    `${String(stripKept(true) + (TAKES[4] ?? 0))}px`,
  );
});

test("a list in a group of its own keeps no room beside docked details for the permanent editor's tab, which its group has not", async () => {
  laidOut();
  const workbench = await openList();
  withRoom(900);
  await act(() =>
    workbench.commands.execute(
      "workbench.action.moveEditorToRightGroup",
      workbench.keys.lookup(null),
    ),
  );
  await settle(1);
  const own = actions().closest<HTMLElement>(".dv-tabs-and-actions-container");
  if (!own || own === strip()) throw new Error("no strip of its own");
  layout.resize(own, 940);
  await settle(1);
  expect(stageOf(actions())).toBe(0);
  fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
  await settle(1);
  expect(grid().parentElement?.style.minWidth).toBe(
    `${String(stripKept(false) + (TAKES[4] ?? 0))}px`,
  );
});

test("the room the details take is read as they dock, without waiting for the list's width to be reported", async () => {
  laidOut();
  await openList();
  withRoom(900);
  const column = grid().parentElement;
  if (!column) throw new Error("no list column");
  Object.defineProperty(column, "clientWidth", {
    configurable: true,
    get: () => (document.querySelector("aside") ? 810 : 1280),
  });
  expect(actions().style.marginRight).toBe("0px");
  fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
  expect(actions().style.marginRight).toBe("470px");
  expect(stageOf(actions())).toBe(4);
});

test("the least a list keeps beside docked details follows the health choice its last stage names", async () => {
  laidOut((row) =>
    row
      .querySelector('button[aria-label^="Rows by health"]')
      ?.textContent.startsWith("Failing") === true
      ? 50
      : 0,
  );
  await openList();
  withRoom(900);
  fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
  await settle(1);
  const column = grid().parentElement;
  if (!column) throw new Error("no list column");
  expect(column.style.minWidth).toBe(
    `${String(stripKept(true) + (TAKES[4] ?? 0))}px`,
  );
  fireEvent.click(
    within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
      "button",
      { name: /^Failing/ },
    ),
  );
  await settle();
  expect(column.style.minWidth).toBe(
    `${String(stripKept(true) + (TAKES[4] ?? 0) - 50)}px`,
  );
});

test("a health just picked keeps the focus while the last stage waits to be measured again", async () => {
  laidOut();
  await openList();
  withRoom(900);
  const failing = within(
    screen.getByRole("group", { name: "Rows by health" }),
  ).getByRole("button", { name: /^Failing/ });
  act(() => {
    failing.focus();
  });
  fireEvent.click(failing);
  await settle();
  expect(failing.getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(failing);
});

test("the filter field keeps its place and its focus while its text, and so the row's width, changes", async () => {
  laidOut(() => (typed() === "" ? 0 : 100));
  await openList(undefined, "twigo://prod-eu/list/v1/pods?q=api");
  withRoom(520);
  expect(stageOf(actions())).toBe(2);
  const field = screen.getByRole<HTMLInputElement>("textbox", {
    name: "Filter rows",
  });
  act(() => {
    field.focus();
  });
  fireEvent.change(field, { target: { value: "" } });
  await settle();
  expect(stageOf(actions())).toBe(2);
  expect(document.activeElement).toBe(field);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBe(field);

  act(() => {
    field.blur();
  });
  await settle(1);
  expect(stageOf(actions())).toBe(3);
  expect(screen.queryByRole("textbox", { name: "Filter rows" })).toBeNull();
});

test("a filter that was on while the stages were learnt does not move a stage when it clears: each count keeps the room it took with no text", async () => {
  laidOut((row) => -counted(row));
  const fake = serving(createFake());
  await openList(fake);
  const pods = fake.stream("list_subscribe");
  withRoom(740);
  const field = screen.getByRole<HTMLInputElement>("textbox", {
    name: "Filter rows",
  });
  const grouped = () => actions().textContent.includes("Group");
  act(() => {
    field.focus();
  });
  fireEvent.change(field, { target: { value: "zzzz" } });
  act(() => {
    pods.push(NOTHING);
  });
  await settle();
  expect(
    screen.getByRole("group", { name: "Rows by health" }).textContent,
  ).toBe("All0Failing0Pending0Healthy0");
  act(() => {
    grid().focus();
  });
  await settle(1);
  withRoom(900);
  withRoom(740);
  const before = grouped();
  act(() => {
    field.focus();
  });
  fireEvent.change(field, { target: { value: "" } });
  act(() => {
    pods.push(listed(pods.request));
  });
  await settle();
  expect(
    screen.getByRole("group", { name: "Rows by health" }).textContent,
  ).toMatch(/^All5,000/);
  expect(grouped()).toBe(before);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBe(field);
  expect(document.activeElement).toBe(field);
});

test("a list opened with a text in its URI, whose counts were never seen without it, keeps its stage while the field has the focus, and settles when it loses it", async () => {
  laidOut((row) => -counted(row));
  const fake = createFake();
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(NOTHING);
    });
    return 1;
  });
  await openList(fake, "twigo://prod-eu/list/v1/pods?q=zzzz");
  const pods = fake.stream("list_subscribe");
  withRoom(740);
  const grouped = () => actions().textContent.includes("Group");
  expect(grouped()).toBe(true);
  const field = screen.getByRole<HTMLInputElement>("textbox", {
    name: "Filter rows",
  });
  act(() => {
    field.focus();
  });
  fireEvent.change(field, { target: { value: "" } });
  act(() => {
    pods.push(listed(pods.request));
  });
  await settle();
  expect(
    screen.getByRole("group", { name: "Rows by health" }).textContent,
  ).toMatch(/^All5,000/);
  expect(grouped()).toBe(true);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBe(field);
  expect(document.activeElement).toBe(field);

  act(() => {
    grid().focus();
  });
  await settle(1);
  expect(grouped()).toBe(false);
});

test("the popover keeps its place while its own padding has the focus, which a strip that widens would take with it", async () => {
  laidOut();
  await openList();
  withRoom(500);
  fireEvent.click(screen.getByRole("button", { name: "Filter rows" }));
  await settle(1);
  const dialog = screen.getByRole("dialog");
  act(() => {
    dialog.focus();
  });
  expect(document.activeElement).toBe(dialog);

  withRoom(900);
  await settle(1);
  expect(stageOf(actions())).toBe(3);
  expect(screen.getByRole("dialog")).toBe(dialog);
  expect(document.activeElement).toBe(dialog);
});

test("the popover keeps its field and its focus when the strip widens, and Escape clears the text before it closes", async () => {
  laidOut();
  await openList();
  withRoom(500);
  fireEvent.click(screen.getByRole("button", { name: "Filter rows" }));
  await settle(1);
  const field = screen.getByRole<HTMLInputElement>("textbox", {
    name: "Filter rows",
  });
  act(() => {
    field.focus();
  });
  fireEvent.change(field, { target: { value: "api" } });
  await settle();

  withRoom(900);
  expect(stageOf(actions())).toBe(3);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBe(field);
  expect(document.activeElement).toBe(field);

  fireEvent.keyDown(field, { key: "Escape" });
  await settle(1);
  expect(field.value).toBe("");
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBe(field);
  fireEvent.keyDown(field, { key: "Escape" });
  await settle(1);
  expect(field.isConnected).toBe(false);
  expect(stageOf(actions())).toBe(0);
});

test("the filter keeps its place while its Clear button has the focus, inline or in the popover", async () => {
  laidOut();
  await openList();
  withRoom(620);
  expect(stageOf(actions())).toBe(2);
  fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
    target: { value: "api" },
  });
  await settle();
  const inline = screen.getByRole("button", { name: "Clear filter rows" });
  act(() => {
    inline.focus();
  });
  withRoom(500);
  await settle(1);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toBeTruthy();
  expect(document.activeElement).toBe(inline);

  act(() => {
    grid().focus();
  });
  await settle(1);
  fireEvent.click(screen.getByRole("button", { name: "Filter rows" }));
  await settle(1);
  const popped = screen.getByRole("button", { name: "Clear filter rows" });
  act(() => {
    popped.focus();
  });
  withRoom(900);
  await settle(1);
  expect(screen.getByRole("button", { name: "Filter rows" })).toBeTruthy();
  expect(document.activeElement).toBe(popped);
});

test("a popover stays open, and the filter an icon, while the focus is on its trigger and the strip widens; closed, it does not open again by itself", async () => {
  laidOut();
  await openList();
  withRoom(500);
  fireEvent.click(screen.getByRole("button", { name: "Filter rows" }));
  await settle(1);
  const trigger = screen.getByRole("button", { name: "Filter rows" });
  act(() => {
    trigger.focus();
  });
  expect(
    document.querySelector("[data-radix-popper-content-wrapper]"),
  ).not.toBeNull();
  withRoom(900);
  await settle(1);
  expect(stageOf(actions())).toBe(3);
  expect(screen.getByRole("button", { name: "Filter rows" })).toBe(trigger);
  expect(
    document.querySelector("[data-radix-popper-content-wrapper]"),
  ).not.toBeNull();
  expect(document.activeElement).toBe(trigger);

  fireEvent.keyDown(trigger, { key: "Escape" });
  await settle(1);
  expect(
    document.querySelector("[data-radix-popper-content-wrapper]"),
  ).toBeNull();
  expect(stageOf(actions())).toBe(0);
  withRoom(500);
  await settle(1);
  expect(screen.getByRole("button", { name: "Filter rows" })).toBeTruthy();
  expect(screen.queryByRole("textbox", { name: "Filter rows" })).toBeNull();
});

test("the list in the strip is its own: a list with narrower actions does not inherit the stage of the one before it", async () => {
  laidOut((row) =>
    row.querySelector('[aria-label^="Rows by health"]') ? 0 : 240,
  );
  const workbench = await openList();
  withRoom(500);
  expect(stageOf(actions())).toBe(3);
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/configmaps");
  });
  await settle();
  expect(actions().querySelector("kbd")).not.toBeNull();
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  expect(stageOf(actions())).toBe(3);
});
