import { act, cleanup, render, screen } from "@testing-library/react";
import { Orientation, type SerializedDockview } from "dockview-react";
import { Bot } from "lucide-react";
import { createFake } from "@twigo/protocol/testing";
import { afterEach, expect, test } from "vitest";
import { testWorkbench } from "../fake";
import type { Workbench } from "../services";
import { nameOf, tabOf } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { STRIP, topGroups } from "./dockTop";

afterEach(cleanup);

type Node = SerializedDockview["grid"]["root"];

const group = (id: string): Node => ({ type: "leaf", data: { id, views: [] } });
const split = (...data: Node[]): Node => ({ type: "branch", data });

const { HORIZONTAL, VERTICAL } = Orientation;

const top = (orientation: Orientation, root: Node) =>
  topGroups({ orientation, root });

test("a dock of one group has it at its top", () => {
  expect(top(HORIZONTAL, split(group("a")))).toEqual(["a"]);
});

test("groups side by side are all at the top, from left to right, and of groups one above another only the upper one", () => {
  expect(top(HORIZONTAL, split(group("a"), group("b"), group("c")))).toEqual([
    "a",
    "b",
    "c",
  ]);
  expect(top(VERTICAL, split(group("a"), group("b")))).toEqual(["a"]);
});

test("each level of a grid lies across the one above it", () => {
  const columns = split(
    split(group("left over"), group("left under")),
    split(split(group("middle"), group("right")), group("right under")),
  );
  expect(top(HORIZONTAL, columns)).toEqual(["left over", "middle", "right"]);
  expect(
    top(VERTICAL, split(split(group("a"), group("b")), group("under"))),
  ).toEqual(["a", "b"]);
});

const A = "twigo://prod-eu/note/a";
const B = "twigo://prod-eu/note/b";
const C = "twigo://prod-eu/note/c";
const LOG = "twigo://prod-eu/log/api";

/** A window whose side bar is hidden, so that its top row says the cluster and what waits. */
async function mounted() {
  const workbench = await testWorkbench();
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>{uri}</p>,
  });
  workbench.editors.register({
    kind: "log",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>{uri}</p>,
  });
  workbench.waits.register({
    order: 1,
    changes: [],
    waits: () => [
      {
        id: "a",
        icon: Bot,
        text: "An agent asks",
        action: { label: "Show", run: () => undefined },
      },
    ],
  });
  workbench.sideBar.show(false);
  render(<WorkbenchView workbench={workbench} />);
  return workbench;
}

const stripOfTab = (uri: string) => tabOf(uri).closest<HTMLElement>(STRIP);

/** Whether a strip is the window's top row, which drags the window, and which of the row's ends it holds. */
function told(uri: string) {
  const strip = stripOfTab(uri);
  const holds = (name: string) =>
    strip?.contains(screen.getByRole("button", { name })) === true;
  return {
    top: strip?.hasAttribute("data-top"),
    drags: strip?.dataset.tauriDragRegion === "deep",
    start: holds("Show the side bar"),
    end: holds("An agent asks"),
  };
}

const TOP = { top: true, drags: true };
const WHOLE = { ...TOP, start: true, end: true };
const UNDER = { top: false, drags: false, start: false, end: false };

const move = (workbench: Workbench, to: "Right" | "Below") =>
  act(() =>
    workbench.commands.execute(
      `workbench.action.moveEditorTo${to}Group`,
      workbench.keys.lookup(null),
    ),
  );

test("the strips along the window's top are its top row, which starts in the first and ends in the last, as the groups split and close", async () => {
  const workbench = await mounted();
  act(() => {
    workbench.editors.open(A);
    workbench.editors.open(B);
  });
  expect(told(A)).toEqual(WHOLE);

  await move(workbench, "Right");
  expect(told(A)).toEqual({ ...TOP, start: true, end: false });
  expect(told(B)).toEqual({ ...TOP, start: false, end: true });

  act(() => {
    workbench.editors.open(C);
  });
  await move(workbench, "Below");
  expect(told(B)).toEqual({ ...TOP, start: false, end: true });
  expect(told(C)).toEqual(UNDER);

  await act(async () => {
    workbench.editors.close(B);
    await Promise.resolve();
  });
  expect(told(A)).toEqual({ ...TOP, start: true, end: false });
  expect(told(C)).toEqual({ ...TOP, start: false, end: true });
});

test("a maximized panel's strip is the window's top row, in place of the editors', until the panel gives the room back", async () => {
  const workbench = await mounted();
  act(() => {
    workbench.editors.open(A);
    workbench.editors.open(LOG);
  });
  expect(told(A)).toEqual(WHOLE);
  expect(told(LOG)).toEqual(UNDER);
  act(() => {
    workbench.spaces.setPanel("prod-eu", { maximized: true });
  });
  expect(told(LOG)).toEqual(WHOLE);
  expect(told(A)).toEqual(UNDER);
  act(() => {
    workbench.spaces.setPanel("prod-eu", { maximized: false });
  });
  expect(told(A)).toEqual(WHOLE);
  expect(told(LOG)).toEqual(UNDER);
});

test("the panel's buttons stand in its top right group, maximized or not, however its groups lie", async () => {
  const workbench = await mounted();
  const OTHER = "twigo://prod-eu/log/web";
  act(() => {
    workbench.editors.open(LOG);
    workbench.editors.open(OTHER);
  });
  const holdsButtons = (uri: string) =>
    stripOfTab(uri)?.contains(
      screen.getByRole("button", { name: "Hide Panel" }),
    );
  expect(holdsButtons(LOG)).toBe(true);
  await act(async () => {
    workbench.editors.moveActive("right", "panel");
    await Promise.resolve();
  });
  expect([LOG, OTHER].map(holdsButtons)).toEqual([false, true]);
  act(() => {
    workbench.spaces.setPanel("prod-eu", { maximized: true });
  });
  expect([LOG, OTHER].map(holdsButtons)).toEqual([false, true]);
  expect(told(OTHER)).toEqual({ ...TOP, start: false, end: true });
});

test("a space with nothing open has the window's top row in the strip of its empty group, and a window with no cluster open in a row of its own", async () => {
  await mounted();
  const row = () =>
    screen
      .getByRole("button", { name: "Show the side bar" })
      .closest<HTMLElement>("[data-top]");
  expect(row()?.matches(STRIP)).toBe(true);
  cleanup();

  const fake = createFake();
  fake.reply("spaces_list", []);
  fake.reply("contexts_watch", () => ({ contexts: [], failures: [] }));
  const workbench = await testWorkbench(fake);
  workbench.sideBar.show(false);
  render(<WorkbenchView workbench={workbench} />);
  expect(row()?.matches(STRIP)).toBe(false);
  expect(row()?.dataset.tauriDragRegion).toBe("deep");
});
