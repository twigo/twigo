import { StrictMode, useEffect } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import type { FakeBackend } from "@twigo/protocol/testing";
import { Field } from "../../test/field";
import { Changes } from "../changes";
import { click, inWorkbench, nameOf, stripOf, tabOf, tabsIn } from "../testing";
import { stored, testWorkbench, threeSpaces } from "../fake";
import { EditorArea } from "../parts/EditorArea";
import { TitleBar } from "../parts/TitleBar";
import type { Workbench } from "../services";
import { WorkbenchView } from "../WorkbenchView";
import type { EditorScope } from "./registry";

afterEach(cleanup);

async function mounted() {
  const workbench = await testWorkbench(threeSpaces());
  const unregister = workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(
    <StrictMode>
      <WorkbenchView workbench={workbench} />
    </StrictMode>,
  );
  const tabs = () =>
    [...document.querySelectorAll(".dv-tab")].map((tab) => ({
      title: tab.textContent,
      preview: tab
        .querySelector("[data-preview]")
        ?.getAttribute("data-preview"),
    }));
  return { workbench, editors: workbench.editors, tabs, unregister };
}

test("opening a URI shows its editor and makes it the active one", async () => {
  const { workbench, editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/first");
  });
  expect(tabs()).toEqual([{ title: "first", preview: "false" }]);
  expect(screen.getByText("body of twigo://prod-eu/note/first")).toBeTruthy();
  expect(editors.active).toBe("twigo://prod-eu/note/first");
  expect(workbench.keys.lookup(null)("editor.type")).toBe("note");
});

test("a preview replaces the previous preview, and pinning keeps it", async () => {
  const { editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
  });
  act(() => {
    editors.open("twigo://prod-eu/note/b", { preview: true });
  });
  expect(tabs()).toEqual([{ title: "b", preview: "true" }]);
  act(() => {
    editors.pin("twigo://prod-eu/note/b");
  });
  act(() => {
    editors.open("twigo://prod-eu/note/c", { preview: true });
  });
  expect(tabs()).toEqual([
    { title: "b", preview: "false" },
    { title: "c", preview: "true" },
  ]);
});

test("opening an open URI focuses it; opening it for good pins it", async () => {
  const { editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
    editors.open("twigo://prod-eu/note/b");
  });
  act(() => {
    editors.open("twigo://prod-eu/note/a");
  });
  expect(editors.active).toBe("twigo://prod-eu/note/a");
  expect(tabs()).toEqual([
    { title: "a", preview: "false" },
    { title: "b", preview: "false" },
  ]);
});

test("an editor with changes of its own is pinned and marked, also when it opens again", async () => {
  const { editors, tabs } = await mounted();
  const marks = () =>
    document.querySelectorAll('[role="img"][aria-label="Unsaved changes"]')
      .length;
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
  });
  act(() => {
    editors.setDirty("twigo://prod-eu/note/a", true);
  });
  expect(tabs()).toEqual([{ title: "a", preview: "false" }]);
  expect(marks()).toBe(1);
  act(() => {
    editors.open("twigo://prod-eu/note/b", { preview: true });
  });
  expect(tabs().map(({ title }) => title)).toEqual(["a", "b"]);
  act(() => {
    editors.close("twigo://prod-eu/note/a");
  });
  expect(marks()).toBe(0);
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
  });
  expect(tabs()).toEqual([
    { title: "b", preview: "true" },
    { title: "a", preview: "false" },
  ]);
  expect(marks()).toBe(1);
  act(() => {
    editors.setDirty("twigo://prod-eu/note/a", false);
  });
  expect(marks()).toBe(0);
});

test("each space keeps its own editors", async () => {
  const { workbench, editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/prod");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([]);
  expect(workbench.keys.lookup(null)("editor.type")).toBeUndefined();
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(tabs()).toEqual([{ title: "prod", preview: "false" }]);
});

test("an editor of another space never lands in the dock of the one shown, and opens once its space is", async () => {
  const { workbench, editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://staging/note/later");
    editors.open("twigo://prod-eu/note/here");
  });
  expect(tabs()).toEqual([{ title: "here", preview: "false" }]);
  expect(editors.active).toBe("twigo://prod-eu/note/here");

  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([{ title: "later", preview: "false" }]);
  expect(editors.active).toBe("twigo://staging/note/later");

  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(tabs()).toEqual([{ title: "here", preview: "false" }]);
});

test("an editor waiting for a space that does not come next is forgotten", async () => {
  const { workbench, editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://staging/note/later");
  });
  act(() => {
    workbench.spaces.select("dev");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([]);
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(tabs()).toEqual([]);
});

test("an editor that waited for a space and is forgotten is reported closed, and one that opens is not", async () => {
  const { workbench, editors } = await mounted();
  const closed: string[] = [];
  editors.onClose((uri) => closed.push(uri));
  act(() => {
    editors.open("twigo://staging/note/opens");
    editors.open("twigo://dev/note/forgotten");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(closed).toEqual(["twigo://dev/note/forgotten"]);
});

test("an editor that waited for a space and is forgotten is reported closed only if that space's layout does not hold it", async () => {
  const { workbench, editors, tabs } = await mounted();
  const closed: string[] = [];
  editors.onClose((uri) => closed.push(uri));
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo://staging/note/kept");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  act(() => {
    editors.open("twigo://staging/note/kept");
    editors.open("twigo://staging/note/gone");
  });
  act(() => {
    workbench.spaces.select("dev");
  });
  expect(closed).toEqual(["twigo://staging/note/gone"]);

  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([{ title: "kept", preview: "false" }]);
});

test("a close for an editor of another space reaches its dock when that space is mounted, whichever space comes first", async () => {
  const { workbench, editors, tabs } = await mounted();
  const closed: string[] = [];
  editors.onClose((uri) => closed.push(uri));
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo://staging/note/dead");
    editors.open("twigo://staging/note/kept");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  act(() => {
    editors.close("twigo://staging/note/dead");
  });
  expect(closed).toEqual([]);

  act(() => {
    workbench.spaces.select("dev");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([{ title: "kept", preview: "false" }]);
  expect(closed).toEqual(["twigo://staging/note/dead"]);
});

test("opening an editor again withdraws a close that waits for its space, and closing one withdraws an open", async () => {
  const { workbench, editors, tabs } = await mounted();
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo://staging/note/again");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  act(() => {
    editors.close("twigo://staging/note/again");
    editors.open("twigo://staging/note/again");
    editors.open("twigo://staging/note/never");
    editors.close("twigo://staging/note/never");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabs()).toEqual([{ title: "again", preview: "false" }]);
});

test("closing the editor that holds the keyboard focus gives it to the editor that becomes active, and closing another does not move it", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <input aria-label={uri} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
    editors.open("twigo://prod-eu/field/c");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/c").focus();
  });

  act(() => {
    editors.close("twigo://prod-eu/field/a");
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/c"),
  );

  act(() => {
    editors.close("twigo://prod-eu/field/c");
  });
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(document.activeElement).not.toBe(document.body);
  expect(
    document.activeElement?.contains(
      screen.getByLabelText("twigo://prod-eu/field/b"),
    ),
  ).toBe(true);
});

test("closing a tab by its X or a middle click gives the focus to the editor that becomes active", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <input aria-label={uri} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
    editors.open("twigo://prod-eu/field/c");
  });
  const inGroup = (uri: string) =>
    document.activeElement !== document.body &&
    (document.activeElement?.contains(screen.getByLabelText(uri)) ?? false);

  const x = screen.getByRole("button", { name: "Close c" });
  act(() => {
    fireEvent.click(x);
  });
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(inGroup("twigo://prod-eu/field/b")).toBe(true);

  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/b").focus();
  });
  const tab = screen.getByRole("button", { name: "Close b" }).parentElement;
  if (!tab) throw new Error("no tab");
  act(() => {
    fireEvent(tab, new MouseEvent("auxclick", { button: 1, bubbles: true }));
  });
  expect(editors.active).toBe("twigo://prod-eu/field/a");
  expect(inGroup("twigo://prod-eu/field/a")).toBe(true);
});

async function elapse() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve));
  });
}

function withFields(workbench: Workbench) {
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} />,
  });
}

test("a click on a tab shows its editor and gives it the focus through the editor's own focus, from the page and from another editor", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/b").focus();
  });

  click(tabOf("twigo://prod-eu/field/a"));
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/field/a");
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );

  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").blur();
  });
  click(tabOf("twigo://prod-eu/field/b"));
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/b"),
  );
});

test("a click on the tab of the active editor gives it the focus it lost", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").blur();
  });
  expect(document.activeElement).toBe(document.body);
  click(tabOf("twigo://prod-eu/field/a"));
  await elapse();
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("a click on a tab whose editor holds no focus of its own leaves the focus on its group", async () => {
  const { editors } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/note/b");
  });
  click(tabOf("twigo://prod-eu/note/a"));
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/note/a");
  const group = document.querySelector(".dv-groupview");
  expect(group?.contains(document.activeElement)).toBe(true);
});

test("pressing a tab's X does not activate its tab before the click closes it", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
    editors.open("twigo://prod-eu/field/c");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/c").focus();
  });
  const x = screen.getByRole("button", { name: "Close a" });
  fireEvent.pointerDown(x, { button: 0 });
  fireEvent.mouseDown(x, { button: 0 });
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/field/c");
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/c"),
  );
  fireEvent.click(x);
  expect(
    document.querySelector('[data-tab-panel-id="twigo://prod-eu/field/a"]'),
  ).toBeNull();
});

test("a tab's X is no focusable element, not even by script, which a control inside a tab may not be, and it closes the tab", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  const x = screen.getByRole("button", { name: "Close a" });
  expect(x.hasAttribute("tabindex")).toBe(false);
  act(() => {
    x.focus();
  });
  expect(document.activeElement).not.toBe(x);
  fireEvent.click(x);
  expect(
    document.querySelector('[data-tab-panel-id="twigo://prod-eu/field/a"]'),
  ).toBeNull();
});

const NATIVE_CONTROLS = "button, select, input, textarea, [contenteditable]";

function pressByAccessibility(tab: HTMLElement) {
  const target =
    tab.querySelector(NATIVE_CONTROLS) ?? tab.querySelector(".twigo-tab-title");
  if (!target) throw new Error("nothing to press in the tab");
  fireEvent.mouseDown(target, { button: 0, detail: 0 });
  fireEvent.mouseUp(target, { button: 0, detail: 0 });
  fireEvent.click(target, { button: 0, detail: 0 });
}

test("an accessibility press on a tab shows its editor like a click and closes nothing", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/b").focus();
  });
  pressByAccessibility(tabOf("twigo://prod-eu/field/a"));
  await elapse();
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/field/a",
    "twigo://prod-eu/field/b",
  ]);
  expect(editors.active).toBe("twigo://prod-eu/field/a");
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("a click on a preview tab shows its editor and leaves it a preview", async () => {
  const { editors, tabs } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
    editors.open("twigo://prod-eu/note/b");
  });
  click(tabOf("twigo://prod-eu/note/a"));
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/note/a");
  expect(tabs()).toEqual([
    { title: "a", preview: "true" },
    { title: "b", preview: "false" },
  ]);
});

test("a click with another button than the left does not activate the tab", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/b").focus();
  });
  fireEvent.mouseDown(tabOf("twigo://prod-eu/field/a"), { button: 2 });
  await elapse();
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/b"),
  );
});

test("a click on the empty part of the tab strip keeps the focus in the editor that holds it", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/b").focus();
  });
  click(stripOf("editor"));
  await elapse();
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/b"),
  );
  expect(editors.active).toBe("twigo://prod-eu/field/b");
});

test("a click on the empty part of a group's tab strip gives the focus to that group's active editor, as VS Code's title does", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  const outside = document.createElement("input");
  document.body.append(outside);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  act(() => {
    outside.focus();
  });
  expect(document.activeElement).toBe(outside);
  click(stripOf("editor"));
  await elapse();
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
  outside.remove();
});

test("opening, moving or a space shown gives the active group the focus that fell to the page, and an editor that can hold it its own", async () => {
  const { workbench, editors } = await mounted();
  const focused: string[] = [];
  const record = (uri: string) => focused.push(uri);
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={record} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  act(() => {
    editors.open("twigo://prod-eu/field/b");
  });
  expect(document.activeElement).not.toBe(document.body);
  expect(focused).toEqual([
    "twigo://prod-eu/field/a",
    "twigo://prod-eu/field/b",
  ]);

  act(() => {
    (document.activeElement as HTMLElement).blur();
  });
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  expect(document.activeElement).not.toBe(document.body);
  expect(focused).toEqual([
    "twigo://prod-eu/field/a",
    "twigo://prod-eu/field/b",
    "twigo://prod-eu/field/a",
  ]);

  act(() => {
    editors.moveActive("right");
  });
  act(() => {
    (document.activeElement as HTMLElement).blur();
  });
  act(() => {
    editors.moveActive("bottom");
  });
  act(() => {
    (document.activeElement as HTMLElement).blur();
  });
  expect(document.activeElement).toBe(document.body);
  const [first, second] = workbench.spaces.list;
  act(() => {
    if (second) workbench.spaces.select(second.id);
  });
  act(() => {
    if (first) workbench.spaces.select(first.id);
  });
  expect(document.activeElement).not.toBe(document.body);
});

test("a focus that fell to a group, as after a diff tab took it, goes to the editor that becomes active", async () => {
  const { workbench, editors } = await mounted();
  const focused: string[] = [];
  const record = (uri: string) => focused.push(uri);
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={record} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/field/b");
  });
  focused.length = 0;
  const group = document.querySelector<HTMLElement>(".dv-groupview");
  group?.focus();
  expect(document.activeElement).toBe(group);

  act(() => {
    editors.close("twigo://prod-eu/field/b");
  });
  expect(focused).toEqual(["twigo://prod-eu/field/a"]);
});

test("a field outside the editors keeps its focus when an editor opens, whether the person asked or not", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <input aria-label={uri} />,
  });
  const outside = document.createElement("input");
  document.body.append(outside);
  outside.focus();
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  expect(document.activeElement).toBe(outside);
  act(() => {
    editors.open("twigo://prod-eu/field/b", { preserveFocus: true });
  });
  expect(document.activeElement).toBe(outside);
  outside.remove();
});

async function apart() {
  const mount = await mounted();
  const focused: string[] = [];
  const record = (uri: string) => focused.push(uri);
  mount.workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={record} />,
  });
  act(() => {
    mount.editors.open("twigo://prod-eu/field/a");
    mount.editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    void mount.workbench.commands.execute(
      "workbench.action.moveEditorToRightGroup",
      mount.workbench.keys.lookup(null),
    );
  });
  act(() => {
    mount.editors.open("twigo://prod-eu/field/c");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  focused.length = 0;
  return { ...mount, focused };
}

test("while an agent's open holds the keys, a dialog gives the focus back to the editor's element it took it from", async () => {
  const { editors, focused } = await apart();
  const field = screen.getByLabelText("twigo://prod-eu/field/a");
  editors.holdKeys();
  const dialog = document.createElement("button");
  document.body.append(dialog);
  dialog.focus();
  act(() => {
    editors.returnFocus(field);
  });
  expect(document.activeElement).toBe(field);
  expect(focused).toEqual([]);
  dialog.remove();
});

test("an open the person asked for gives its editor the focus an editor on screen held", async () => {
  const { editors, focused } = await apart();
  act(() => {
    editors.open("twigo://prod-eu/field/b");
  });
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(focused).toEqual(["twigo://prod-eu/field/b"]);
});

test("an open that comes on its own leaves the focus of an editor on screen where it is", async () => {
  const { editors, focused } = await apart();
  act(() => {
    editors.open("twigo://prod-eu/field/b", { preserveFocus: true });
  });
  expect(editors.active).toBe("twigo://prod-eu/field/b");
  expect(focused).toEqual([]);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("an open that comes on its own takes a focus that fell to the dock's own elements, such as a click on a bar's button in WebKit", async () => {
  const { editors, focused } = await apart();
  const container = document.querySelector<HTMLElement>(
    ".dv-content-container",
  );
  container?.focus();
  expect(document.activeElement).toBe(container);
  act(() => {
    editors.open("twigo://prod-eu/field/b", { preserveFocus: true });
  });
  expect(focused).toEqual(["twigo://prod-eu/field/b"]);
});

test("an open of an editor that already holds the focus leaves it where it is", async () => {
  const { editors, focused } = await apart();
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  expect(focused).toEqual([]);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("a pick that quick access gave the focus back to before the editor opened still gives the editor the focus", async () => {
  const { workbench, editors, focused } = await apart();
  workbench.quickAccess.register({
    prefix: "go ",
    placeholder: "Go",
    help: "Go",
    items: () => [{ id: "b", label: "b" }],
    accept: (item) => {
      editors.open(`twigo://prod-eu/field/${item.id}`);
    },
  });
  act(() => {
    workbench.quickAccess.show("go ");
  });
  await act(() => workbench.quickAccess.accept({ id: "b", label: "b" }));
  expect(focused).toEqual(["twigo://prod-eu/field/b"]);
});

test("closing an editor says so, while moving it or switching spaces does not", async () => {
  const { workbench, editors } = await mounted();
  const closed: string[] = [];
  editors.onClose((uri) => closed.push(uri));
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/note/b");
  });
  act(() => {
    void workbench.commands.execute(
      "workbench.action.moveEditorToRightGroup",
      workbench.keys.lookup(null),
    );
  });
  expect(
    document.querySelectorAll(
      ".twigo-dockview:not(.twigo-panel) .dv-groupview",
    ),
  ).toHaveLength(2);
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(closed).toEqual([]);
  act(() => {
    editors.close("twigo://prod-eu/note/b");
  });
  expect(closed).toEqual(["twigo://prod-eu/note/b"]);
});

test("an open that reaches an editor already open says so, and one that makes the editor does not", async () => {
  const { editors } = await mounted();
  const again: string[] = [];
  editors.onOpenedAgain((uri) => again.push(uri));
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/note/b");
  });
  expect(again).toEqual([]);
  act(() => {
    editors.open("twigo://prod-eu/note/a");
  });
  act(() => {
    editors.open("twigo://prod-eu/note/b", { preview: true });
  });
  expect(again).toEqual(["twigo://prod-eu/note/a", "twigo://prod-eu/note/b"]);
});

test("a URI nothing opens, or one that does not parse, fails loudly", async () => {
  const { editors } = await mounted();
  expect(() => {
    editors.open("twigo://prod-eu/nowhere/x");
  }).toThrow("no editor opens twigo://prod-eu/nowhere/x");
  expect(editors.resolve("stale")).toBeUndefined();
  expect(() => {
    editors.open("stale");
  }).toThrow("no editor opens stale");
});

test("an editor of no space opens in whichever space is shown, and a shared link opens nothing", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "extension",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo:///extension/acme");
  });
  expect(editors.active).toBe("twigo:///extension/acme");
  const shared = "twigo:///share/note/a?cluster=https%3A%2F%2Fapi.example.com";
  expect(editors.resolve(shared)).toBeUndefined();
  expect(() => {
    editors.open(shared);
  }).toThrow(`no editor opens ${shared}`);
});

test.each([
  "share",
  "helmList",
  "helm_list",
  "helm-",
  "-helm",
  "helm--list",
  "2list",
  "Object",
  "",
])("%j is no kind an editor can register", async (kind) => {
  const { workbench } = await mounted();
  expect(() =>
    workbench.editors.register({
      kind,
      title: nameOf,
      component: () => null,
    }),
  ).toThrow(`${kind} is not a kind`);
});

test("the editor closed last is looked up and reopened by its kind", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/field/b");
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/note/a");
    editors.dismiss("twigo://prod-eu/field/b");
  });
  expect(editors.lastClosed("prod-eu")).toBe("twigo://prod-eu/field/b");
  expect(editors.lastClosed("prod-eu", "note")).toBe("twigo://prod-eu/note/a");
  act(() => {
    editors.reopen("prod-eu", "note");
  });
  expect(editors.active).toBe("twigo://prod-eu/note/a");
  expect(editors.lastClosed("prod-eu", "note")).toBeUndefined();
});

test("the editor commands work on a restored editor nothing opens", async () => {
  const { workbench, editors, tabs, unregister } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a", { preview: true });
  });
  act(() => {
    workbench.spaces.select("staging");
    unregister();
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(screen.getByText("Nothing opens this")).toBeTruthy();
  const lookup = workbench.keys.lookup(null);
  expect(lookup("editor.type")).toBeUndefined();
  await act(() =>
    workbench.commands.execute("workbench.action.keepEditor", lookup),
  );
  expect(tabs()).toEqual([{ title: "a", preview: "false" }]);
  await act(() =>
    workbench.commands.execute("workbench.action.closeActiveEditor", lookup),
  );
  expect(tabs()).toEqual([]);
});

test("a title an editor sets as it mounts in a restored layout reaches its tab", async () => {
  const workbench = await testWorkbench(threeSpaces());
  let renamed = false;
  workbench.editors.register({
    kind: "late",
    title: nameOf,
    component: function Late({ uri }) {
      useEffect(() => {
        if (renamed) workbench.editors.setTitle(uri, "Renamed");
      }, [uri]);
      return <p>body of {uri}</p>;
    },
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/late/a");
  });
  await act(() => Promise.resolve());
  cleanup();
  renamed = true;
  render(<WorkbenchView workbench={workbench} />);
  expect(workbench.editors.title("twigo://prod-eu/late/a")).toBe("Renamed");
  expect(document.querySelector(".dv-tab")?.textContent).toBe("Renamed");
});

test("a restored layout's tab says the namespaces its editor owns after the title the editor sets as it mounts, and the editor's name stays without them", async () => {
  const workbench = await testWorkbench(threeSpaces());
  let renamed = false;
  workbench.editors.register({
    kind: "late",
    title: nameOf,
    scope: () => ({ namespaces: ["payments"], own: true, tooltip: "own" }),
    component: function Late({ uri }) {
      useEffect(() => {
        if (renamed) workbench.editors.setTitle(uri, "Renamed");
      }, [uri]);
      return <p>body of {uri}</p>;
    },
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/late/a");
  });
  await act(() => Promise.resolve());
  expect(screen.getByRole("tab", { name: "a · payments" })).toBeTruthy();
  cleanup();
  renamed = true;
  render(<WorkbenchView workbench={workbench} />);
  expect(screen.getByRole("tab", { name: "Renamed · payments" })).toBeTruthy();
  expect(workbench.editors.title("twigo://prod-eu/late/a")).toBe("Renamed");
});

const PLACED = "twigo://prod-eu/placed/a";

async function placed(
  fake: FakeBackend,
  scope: { current: EditorScope | undefined },
  setsTitle?: string,
) {
  const workbench = await testWorkbench(fake);
  const moved = new Changes();
  workbench.editors.register({
    kind: "placed",
    title: nameOf,
    scope: () => scope.current,
    scopeChanges: moved,
    component: function Placed({ uri }) {
      useEffect(() => {
        if (setsTitle) workbench.editors.setTitle(uri, setsTitle);
      }, [uri]);
      return <p>body of {uri}</p>;
    },
  });
  const view = render(
    <>
      <TitleBar />
      <EditorArea />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  return { workbench, moved, container: view.container };
}

type Placed = Awaited<ReturnType<typeof placed>>;

function readings({ workbench, container }: Placed) {
  return {
    title: workbench.editors.title(PLACED),
    crumb: container.querySelector("header > div:first-child > span:last-child")
      ?.textContent,
    recent: workbench.recent.list("prod-eu").map(({ title }) => title),
    tab: tabOf(PLACED).getAttribute("aria-label"),
  };
}

const OWN: EditorScope = {
  namespaces: ["payments"],
  tooltip: "own",
  own: true,
};

async function restarted(
  scope: { current: EditorScope | undefined },
  setsTitle?: string,
) {
  const fake = threeSpaces();
  const first = await placed(fake, scope, setsTitle);
  act(() => {
    first.workbench.editors.open(PLACED);
  });
  await act(() => Promise.resolve());
  const fresh = readings(first);
  cleanup();
  await first.workbench.state.settled();
  const next = threeSpaces();
  next.reply("state_load", stored(fake));
  return { fresh, second: await placed(next, scope) };
}

test("a layout restored after a restart names an own-scope editor as a fresh open does, before the editor sets its title", async () => {
  const { fresh, second } = await restarted({ current: OWN });
  expect(fresh).toEqual({
    title: "a",
    crumb: "a",
    recent: ["a"],
    tab: "a · payments",
  });
  expect(readings(second)).toEqual(fresh);
});

test("a restored editor is called what the editor was called, not the words its tab showed", async () => {
  const { second } = await restarted({ current: OWN }, "Alpha");
  expect(readings(second)).toEqual({
    title: "Alpha",
    crumb: "Alpha",
    recent: ["Alpha"],
    tab: "Alpha · payments",
  });
});

test("a tab its space brings back never reads its editor's name without the namespaces it owns", async () => {
  const view = await placed(threeSpaces(), { current: OWN });
  act(() => {
    view.workbench.editors.open(PLACED);
  });
  await act(() => Promise.resolve());
  act(() => {
    view.workbench.spaces.select("staging");
  });
  await act(() => Promise.resolve());
  const names: (string | null)[] = [];
  const observer = new MutationObserver((records) => {
    for (const record of records) {
      if ((record.target as HTMLElement).dataset.tabPanelId !== PLACED)
        continue;
      names.push(
        record.oldValue,
        (record.target as HTMLElement).getAttribute("aria-label"),
      );
    }
  });
  observer.observe(document.body, {
    attributes: true,
    subtree: true,
    attributeFilter: ["aria-label"],
    attributeOldValue: true,
  });
  act(() => {
    view.workbench.spaces.select("prod-eu");
  });
  await act(() => Promise.resolve());
  observer.disconnect();
  expect(names).not.toContain("a");
  expect(readings(view).tab).toBe("a · payments");
});

test("a restored tab drops the namespaces as its editor's scope goes, as a fresh one does", async () => {
  const scope: { current: EditorScope | undefined } = { current: OWN };
  const { second } = await restarted(scope);
  scope.current = undefined;
  act(() => {
    second.moved.emit();
  });
  expect(readings(second)).toEqual({
    title: "a",
    crumb: "a",
    recent: ["a"],
    tab: "a",
  });
});
