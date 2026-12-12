import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { House, PanelBottom } from "lucide-react";
import { afterEach, expect, test, vi } from "vitest";
import type { FakeBackend } from "@twigo/protocol/testing";
import { useEditorShown } from "../react";
import { stored, testWorkbench, threeSpaces } from "../fake";
import { Field } from "../../test/field";
import { click, nameOf, tabOf, tabsIn } from "../testing";
import { WorkbenchView } from "../WorkbenchView";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const shown = new Map<string, boolean>();

function Shown({ uri }: { uri: string }) {
  shown.set(uri, useEditorShown());
  return null;
}

async function mounted(fake: FakeBackend = threeSpaces()) {
  const workbench = await testWorkbench(fake);
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>note {uri}</p>,
  });
  workbench.editors.register({
    kind: "session",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>session {uri}</p>,
  });
  workbench.editors.register({
    kind: "shown",
    title: nameOf,
    component: Shown,
  });
  workbench.editors.register({
    kind: "panelshown",
    area: "panel",
    title: nameOf,
    component: Shown,
  });
  render(<WorkbenchView workbench={workbench} />);
  const space = () => workbench.spaces.active?.id ?? "";
  const panel = () => workbench.spaces.state(space()).parts.panel;
  return { workbench, editors: workbench.editors, space, panel };
}

test("an editor of the panel opens there, shows the panel, and leaves the editor area's active editor", async () => {
  const { editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
  });
  expect(panel().visible).toBe(false);
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  expect(panel().visible).toBe(true);
  expect(editors.active).toBe("twigo://prod-eu/note/a");
  expect(editors.activeIn("panel")).toBe("twigo://prod-eu/session/x");
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/a"]);
});

test("an editor is shown only while it is the active tab of its group and no maximized panel covers its area", async () => {
  const { workbench, editors, space } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/shown/a");
    editors.open("twigo://prod-eu/session/x");
  });
  expect(shown.get("twigo://prod-eu/shown/a")).toBe(true);
  act(() => {
    editors.open("twigo://prod-eu/shown/b");
  });
  expect(shown.get("twigo://prod-eu/shown/a")).toBe(false);
  expect(shown.get("twigo://prod-eu/shown/b")).toBe(true);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { maximized: true });
  });
  expect(shown.get("twigo://prod-eu/shown/b")).toBe(false);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { maximized: false });
  });
  expect(shown.get("twigo://prod-eu/shown/b")).toBe(true);
});

test("an editor of the panel is shown only while it is the active tab of its group and the panel shows, maximized or not", async () => {
  const { workbench, editors, space } = await mounted();
  const uri = "twigo://prod-eu/panelshown/a";
  act(() => {
    editors.open(uri);
  });
  expect(shown.get(uri)).toBe(true);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { maximized: true });
  });
  expect(shown.get(uri)).toBe(true);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(shown.get(uri)).toBe(false);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: true });
  });
  expect(shown.get(uri)).toBe(true);
});

test("a focus that fell to the page goes to the panel when it is maximized over the editors", async () => {
  const { workbench, editors, space } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/shown/a");
    editors.open("twigo://prod-eu/session/x");
  });
  act(() => {
    (document.activeElement as HTMLElement).blur();
  });
  expect(document.activeElement).toBe(document.body);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { maximized: true });
  });
  expect(document.activeElement?.closest('[aria-label="Panel"]')).toBeTruthy();
});

function withFields(
  workbench: Awaited<ReturnType<typeof mounted>>["workbench"],
) {
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} />,
  });
  workbench.editors.register({
    kind: "input",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <input aria-label={uri} />,
  });
}

test("hiding the panel moves the focus it held to the editor area's active editor", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("hiding the panel leaves the page without a focus when the editor area has no editor", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(document.activeElement).toBe(document.body);
});

test("hiding the panel does not take a focus that is elsewhere", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  const outside = document.body.appendChild(document.createElement("input"));
  act(() => {
    outside.focus();
  });
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(document.activeElement).toBe(outside);
  outside.remove();
});

test("a panel maximized over the editor area takes the focus the editors held", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  await act(() =>
    workbench.commands.execute(
      "workbench.action.maximizePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(workbench.spaces.state(space()).parts.panel.maximized).toBe(true);
  expect(document.activeElement?.closest('[aria-label="Panel"]')).toBeTruthy();
});

const panelElement = () => document.querySelector('[aria-label="Panel"]');

test("the panel is inert while hidden and the editor area while a maximized panel covers it", async () => {
  const { workbench, editors, space } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/session/x");
  });
  const note = () => screen.getByText("note twigo://prod-eu/note/a");
  expect(panelElement()?.hasAttribute("inert")).toBe(false);
  expect(note().closest("[inert]")).toBeNull();
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(panelElement()?.hasAttribute("inert")).toBe(true);
  expect(note().closest("[inert]")).toBeNull();
  act(() => {
    workbench.spaces.setPart(space(), "panel", {
      visible: true,
      maximized: true,
    });
  });
  expect(panelElement()?.hasAttribute("inert")).toBe(false);
  expect(note().closest("[inert]")).not.toBeNull();
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(panelElement()?.hasAttribute("inert")).toBe(true);
  expect(note().closest("[inert]")).toBeNull();
});

function withSideBar(
  workbench: Awaited<ReturnType<typeof mounted>>["workbench"],
) {
  act(() => {
    workbench.views.registerContainer({
      id: "test.bar",
      title: "Bar",
      icon: PanelBottom,
      location: "sidebar",
    });
    workbench.views.registerView({
      id: "test.tree",
      title: "Tree",
      container: "test.bar",
      component: () => <input aria-label="tree" />,
    });
  });
}

const sideBar = () =>
  document.querySelector('section[aria-label="Primary Side Bar"]');

test("a side bar is inert while it is hidden, and the focus it held goes to the editor area's active editor", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  withSideBar(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  expect(sideBar()?.hasAttribute("inert")).toBe(false);
  act(() => {
    screen.getByLabelText("tree").focus();
  });
  act(() => {
    workbench.spaces.setPart(space(), "sidebar", { visible: false });
  });
  expect(sideBar()?.hasAttribute("inert")).toBe(true);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
  act(() => {
    workbench.spaces.setPart(space(), "sidebar", { visible: true });
  });
  expect(sideBar()?.hasAttribute("inert")).toBe(false);
});

test("the focus does not go back into a side bar that was hidden meanwhile", async () => {
  refuseInertFocus();
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  withSideBar(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  act(() => {
    screen.getByLabelText("tree").focus();
  });
  act(() => {
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  act(() => {
    workbench.spaces.setPart(space(), "sidebar", { visible: false });
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/input/x");
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("the focus leaves a part before the part goes inert", async () => {
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  const inertAtFocus: boolean[] = [];
  const record = () => {
    inertAtFocus.push(panelElement()?.hasAttribute("inert") ?? false);
  };
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  document.addEventListener("focusin", record);
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  document.removeEventListener("focusin", record);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
  expect(inertAtFocus.length).toBeGreaterThan(0);
  expect(inertAtFocus.every((inert) => !inert)).toBe(true);
  expect(panelElement()?.hasAttribute("inert")).toBe(true);
});

test("an area that an open reveals takes the focus once it is no longer inert", async () => {
  const { workbench, editors, space } = await mounted();
  const inertAtFocus: string[] = [];
  const root = (area: string) =>
    area === "panel"
      ? panelElement()
      : document.querySelector(".twigo-dockview:not(.twigo-panel)");
  const focusing = (area: string) => () => {
    const inert = root(area)?.closest("[inert]") ?? null;
    inertAtFocus.push(`${area}:${String(inert !== null)}`);
  };
  const focusInEditors = focusing("editor");
  const focusInPanel = focusing("panel");
  workbench.editors.register({
    kind: "focusing",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={focusInEditors} />,
  });
  workbench.editors.register({
    kind: "shell",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={focusInPanel} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  expect(panelElement()?.hasAttribute("inert")).toBe(true);
  act(() => {
    editors.open("twigo://prod-eu/shell/a");
  });
  expect(inertAtFocus).toEqual(["panel:false"]);

  act(() => {
    workbench.spaces.setPart(space(), "panel", { maximized: true });
  });
  expect(root("editor")?.closest("[inert]")).not.toBeNull();
  expect(root("panel")?.closest("[inert]")).toBeNull();
  inertAtFocus.length = 0;
  act(() => {
    editors.open("twigo://prod-eu/focusing/b");
  });
  expect(inertAtFocus).toEqual(["editor:false"]);
});

test("the focus goes back to an element that can take it, else to the editor area's active editor", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  const back = document.body.appendChild(document.createElement("button"));
  const held = document.body.appendChild(document.createElement("input"));
  act(() => {
    held.focus();
    editors.returnFocus(back);
  });
  expect(document.activeElement).toBe(back);

  act(() => {
    held.focus();
    back.disabled = true;
    editors.returnFocus(back);
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );

  act(() => {
    held.focus();
    editors.returnFocus(document.body);
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );

  act(() => {
    held.focus();
    editors.returnFocus(undefined);
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
  back.remove();
  held.remove();
});

test("with no editor to take it, what held the focus lets go of it", async () => {
  const { editors } = await mounted();
  const held = document.body.appendChild(document.createElement("input"));
  const gone = document.createElement("button");
  act(() => {
    held.focus();
    editors.returnFocus(gone);
  });
  expect(document.activeElement).toBe(document.body);
  held.remove();
});

test("quick access closes onto the active editor when the element it would restore cannot take the focus", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  const terminal = screen.getByLabelText("twigo://prod-eu/input/x");
  act(() => {
    terminal.focus();
  });
  act(() => {
    workbench.quickAccess.show("");
  });
  const field = document.body.appendChild(document.createElement("input"));
  act(() => {
    field.focus();
    (terminal as HTMLInputElement).disabled = true;
    workbench.quickAccess.hide();
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
  field.remove();
});

test("an open URI is focused where it is, in either area", async () => {
  const { workbench, editors, space } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
    editors.open("twigo://prod-eu/session/y");
  });
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  expect(tabsIn("panel").sort()).toEqual([
    "twigo://prod-eu/session/x",
    "twigo://prod-eu/session/y",
  ]);
  expect(editors.activeIn("panel")).toBe("twigo://prod-eu/session/x");
  expect(workbench.spaces.state(space()).parts.panel.visible).toBe(true);
});

test("closing a panel editor tells the close listeners, and its title can change", async () => {
  const { editors } = await mounted();
  const closed = vi.fn();
  editors.onClose(closed);
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  act(() => {
    editors.setTitle("twigo://prod-eu/session/x", "Logs · pod x");
  });
  expect(editors.title("twigo://prod-eu/session/x")).toBe("Logs · pod x");
  act(() => {
    editors.close("twigo://prod-eu/session/x");
  });
  expect(closed).toHaveBeenCalledWith("twigo://prod-eu/session/x");
  expect(tabsIn("panel")).toEqual([]);
});

test("closing the panel's last editor gives the focus to the editor area's active group", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "input",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <input aria-label={uri} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  act(() => {
    editors.close("twigo://prod-eu/input/x");
  });
  expect(tabsIn("panel")).toEqual([]);
  expect(document.activeElement).not.toBe(document.body);
  expect(
    document.activeElement?.contains(
      screen.getByText("note twigo://prod-eu/note/a"),
    ),
  ).toBe(true);
});

test("the panel maximizes, restores and hides by its commands, and its menu offers the one that applies", async () => {
  const { workbench, panel } = await mounted();
  act(() => {
    workbench.editors.open("twigo://prod-eu/session/x");
  });
  const offered = () =>
    workbench
      .actions("panel/title", workbench.keys.lookup(null))
      .flat()
      .map((action) => action.id);
  expect(offered()).toEqual([
    "workbench.action.maximizePanel",
    "workbench.action.closePanel",
  ]);
  await act(() =>
    workbench.commands.execute(
      "workbench.action.maximizePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(panel()).toEqual({ visible: true, maximized: true });
  expect(offered()).toEqual([
    "workbench.action.restorePanel",
    "workbench.action.closePanel",
  ]);
  await act(() =>
    workbench.commands.execute(
      "workbench.action.closePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(panel()).toEqual({ visible: false, maximized: true });
});

test("Maximize Panel Size is neither listed nor run while the panel holds no editor", async () => {
  const { workbench, editors, panel } = await mounted();
  const lookup = () => workbench.keys.lookup(null);
  const listed = async () => {
    await act(async () => {
      workbench.quickAccess.show(">Maximize Panel");
      await Promise.resolve();
    });
    const rows = [...document.querySelectorAll("[role=option]")].map(
      (row) => row.textContent,
    );
    act(() => {
      workbench.quickAccess.hide();
    });
    return rows.some((row) => row.includes("Maximize Panel Size"));
  };
  await act(() =>
    workbench.commands.execute("workbench.action.togglePanel", lookup()),
  );
  expect(panel().visible).toBe(true);
  expect(await listed()).toBe(false);
  await act(() => maximize(workbench));
  expect(panel().maximized).toBe(false);

  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  expect(await listed()).toBe(true);
  await act(() => maximize(workbench));
  expect(panel().maximized).toBe(true);
});

test("the panel's layout comes back with its space", async () => {
  const { workbench, editors, space } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  await act(() => Promise.resolve());
  const saved = workbench.spaces.state(space()).panelEditors;
  expect(JSON.stringify(saved)).toContain("twigo://prod-eu/session/x");
  cleanup();
  expect(workbench.spaces.state(space()).parts.panel.visible).toBe(true);
  render(<WorkbenchView workbench={workbench} />);
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
});

test("the layouts of both areas come back from what was stored, as a restart reads them", async () => {
  const fake = threeSpaces();
  const first = await mounted(fake);
  act(() => {
    first.editors.open("twigo://prod-eu/note/a", { preview: false });
    first.editors.open("twigo://prod-eu/note/b", { preview: false });
    first.editors.open("twigo://prod-eu/session/x");
    first.editors.open("twigo://prod-eu/session/y");
  });
  await act(() => Promise.resolve());
  cleanup();
  await first.workbench.state.settled();

  const restarted = threeSpaces();
  restarted.reply("state_load", stored(fake));
  await mounted(restarted);
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/note/a",
    "twigo://prod-eu/note/b",
  ]);
  expect(tabsIn("panel")).toEqual([
    "twigo://prod-eu/session/x",
    "twigo://prod-eu/session/y",
  ]);
});

test("an editor that opens in the editor area restores a maximized panel", async () => {
  const { workbench, editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  await act(() =>
    workbench.commands.execute(
      "workbench.action.maximizePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(panel()).toEqual({ visible: true, maximized: true });
  act(() => {
    editors.open("twigo://prod-eu/note/a");
  });
  expect(panel()).toEqual({ visible: true, maximized: false });
});

test("closing the active editor closes the panel's while the panel has the focus", async () => {
  const { workbench, editors } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/session/x");
  });
  const panel = document.querySelector('[aria-label="Panel"]');
  const focusable = panel?.querySelector<HTMLElement>("p") ?? null;
  focusable?.setAttribute("tabindex", "-1");
  focusable?.focus();
  await act(() =>
    workbench.commands.execute(
      "workbench.action.closeActiveEditor",
      workbench.keys.lookup(document.activeElement),
    ),
  );
  expect(tabsIn("panel")).toEqual([]);
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/a"]);
});

test("the panel's tabs come back after a switch to another space and back", async () => {
  const { workbench, editors, space } = await mounted();
  const first = space();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  const other = workbench.spaces.list.find((each) => each.id !== first);
  if (!other) throw new Error("the fake lists one space");
  act(() => {
    workbench.spaces.select(other.id);
  });
  expect(tabsIn("panel")).toEqual([]);
  act(() => {
    workbench.spaces.select(first);
  });
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
});

function withTerminal(
  workbench: Awaited<ReturnType<typeof mounted>>["workbench"],
) {
  workbench.editors.register({
    kind: "terminal",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} />,
  });
}

function refuseInertFocus() {
  const focus = Reflect.get(HTMLElement.prototype, "focus");
  vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (
    this: HTMLElement,
    options?: FocusOptions,
  ) {
    if (this.closest("[inert]") === null) focus.call(this, options);
  });
}

const maximize = (
  workbench: Awaited<ReturnType<typeof mounted>>["workbench"],
) =>
  workbench.commands.execute(
    "workbench.action.maximizePanel",
    workbench.keys.lookup(null),
  );

test("a space that comes back with a maximized panel gives the focus to the panel", async () => {
  refuseInertFocus();
  const { workbench, editors, space } = await mounted();
  withFields(workbench);
  withTerminal(workbench);
  const first = space();
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/terminal/x");
  });
  await act(() => maximize(workbench));
  const other = workbench.spaces.list.find((each) => each.id !== first);
  if (!other) throw new Error("the fake lists one space");
  act(() => {
    workbench.spaces.select(other.id);
  });
  act(() => {
    workbench.spaces.select(first);
  });
  await act(() => Promise.resolve());
  expect(workbench.spaces.state(first).parts.panel.maximized).toBe(true);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/terminal/x"),
  );
});

test("an area that a maximized panel covers gives the focus back to the panel, not to the page", async () => {
  refuseInertFocus();
  const { workbench, editors } = await mounted();
  withFields(workbench);
  withTerminal(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/terminal/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  act(() => {
    workbench.quickAccess.show("");
  });
  await act(() => maximize(workbench));
  act(() => {
    workbench.quickAccess.hide();
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/terminal/x"),
  );
});

test("with no editor in the editor area, the focus goes back to the panel's", async () => {
  const { workbench, editors } = await mounted();
  withTerminal(workbench);
  act(() => {
    editors.open("twigo://prod-eu/terminal/x");
  });
  const held = document.body.appendChild(document.createElement("input"));
  act(() => {
    held.focus();
    editors.returnFocus(undefined);
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/terminal/x"),
  );
  held.remove();
});

test("a hidden panel is not asked for the focus", async () => {
  const { workbench, editors, space } = await mounted();
  const focus = vi.fn();
  workbench.editors.register({
    kind: "terminal",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} focus={focus} />,
  });
  act(() => {
    editors.open("twigo://prod-eu/terminal/x");
  });
  focus.mockClear();
  act(() => {
    workbench.spaces.setPart(space(), "panel", { visible: false });
  });
  act(() => {
    editors.returnFocus(undefined);
  });
  expect(focus).not.toHaveBeenCalled();
});

test("closing the active editor closes the panel's while a maximized panel covers the editors, whatever has the focus", async () => {
  const { workbench, editors } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/session/x");
  });
  await act(() => maximize(workbench));
  const outside = document.body.appendChild(document.createElement("button"));
  act(() => {
    outside.focus();
  });
  const close = () =>
    workbench.commands.execute(
      "workbench.action.closeActiveEditor",
      workbench.keys.lookup(document.activeElement),
    );
  await act(close);
  expect(tabsIn("panel")).toEqual([]);
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/a"]);
  outside.remove();
});

test("Close, Keep and Move Editor act on the panel's active editor while a maximized panel covers the home, whatever has the focus", async () => {
  const workbench = await testWorkbench(threeSpaces());
  workbench.editors.register({
    kind: "home",
    title: () => "Home",
    icon: ({ className }) => <House className={className} />,
    permanent: (space) => `twigo://${space}/home`,
    component: ({ uri }) => <p>home {uri}</p>,
  });
  workbench.editors.register({
    kind: "session",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>session {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/session/x");
  });
  await act(() =>
    workbench.commands.execute(
      "workbench.action.maximizePanel",
      workbench.keys.lookup(null),
    ),
  );
  const outside = document.body.appendChild(document.createElement("button"));
  act(() => {
    outside.focus();
  });
  expect(workbench.editors.active).toBe("twigo://prod-eu/home");
  const lookup = () => workbench.keys.lookup(document.activeElement);
  for (const id of [
    "workbench.action.closeActiveEditor",
    "workbench.action.keepEditor",
    "workbench.action.moveEditorToRightGroup",
    "workbench.action.moveEditorToBelowGroup",
  ]) {
    expect(workbench.commands.enabled(id, lookup()), id).toBe(true);
  }
  await act(() =>
    workbench.commands.execute("workbench.action.closeActiveEditor", lookup()),
  );
  expect(tabsIn("panel")).toEqual([]);
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/home"]);
  outside.remove();
});

test("Close, Keep and Move Editor stay off on the home under a maximized panel that the app's own close left empty", async () => {
  const workbench = await testWorkbench(threeSpaces());
  workbench.editors.register({
    kind: "home",
    title: () => "Home",
    icon: ({ className }) => <House className={className} />,
    permanent: (space) => `twigo://${space}/home`,
    component: ({ uri }) => <p>home {uri}</p>,
  });
  workbench.editors.register({
    kind: "session",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>session {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/session/x");
  });
  await act(() =>
    workbench.commands.execute(
      "workbench.action.maximizePanel",
      workbench.keys.lookup(null),
    ),
  );
  act(() => {
    workbench.editors.close("twigo://prod-eu/session/x");
  });
  const outside = document.body.appendChild(document.createElement("button"));
  act(() => {
    outside.focus();
  });
  const lookup = workbench.keys.lookup(document.activeElement);
  expect(tabsIn("panel")).toEqual([]);
  expect(lookup("panelMaximized")).toBe(true);
  for (const id of [
    "workbench.action.closeActiveEditor",
    "workbench.action.keepEditor",
    "workbench.action.moveEditorToRightGroup",
    "workbench.action.moveEditorToBelowGroup",
  ]) {
    expect(workbench.commands.enabled(id, lookup), id).toBe(false);
  }
  outside.remove();
});

const CLOSERS: readonly [
  string,
  (workbench: Awaited<ReturnType<typeof mounted>>["workbench"]) => unknown,
][] = [
  [
    "its tab's X",
    () => {
      click(screen.getByRole("button", { name: "Close x" }));
    },
  ],
  [
    "a middle click",
    () => {
      const tab = screen.getByRole("button", { name: "Close x" }).parentElement;
      if (!tab) throw new Error("no tab");
      fireEvent(tab, new MouseEvent("auxclick", { button: 1, bubbles: true }));
    },
  ],
  [
    "⌘W",
    () => {
      fireEvent.keyDown(document.activeElement ?? document.body, {
        code: "KeyW",
        key: "w",
        metaKey: true,
      });
    },
  ],
  [
    "Backspace on its tab",
    () => {
      act(() => {
        tabOf("twigo://prod-eu/session/x").focus();
      });
      fireEvent.keyDown(tabOf("twigo://prod-eu/session/x"), {
        key: "Backspace",
      });
    },
  ],
  [
    "Delete on its tab",
    () => {
      act(() => {
        tabOf("twigo://prod-eu/session/x").focus();
      });
      fireEvent.keyDown(tabOf("twigo://prod-eu/session/x"), { key: "Delete" });
    },
  ],
  [
    "Close Editor from the palette",
    async (workbench) => {
      await act(async () => {
        workbench.quickAccess.show(">Close Editor");
        await Promise.resolve();
      });
      fireEvent.keyDown(screen.getByRole("combobox"), {
        key: "Enter",
        code: "Enter",
      });
      await act(() => Promise.resolve());
    },
  ],
];

test.each(CLOSERS)(
  "closing the panel's last editor by %s leaves maximize, hides the panel and keeps its layout",
  async (_gesture, close) => {
    const { workbench, editors, panel } = await mounted();
    act(() => {
      editors.open("twigo://prod-eu/note/a");
      editors.open("twigo://prod-eu/session/x");
    });
    await act(() => maximize(workbench));
    expect(panel()).toEqual({ visible: true, maximized: true });
    await close(workbench);
    expect(tabsIn("panel")).toEqual([]);
    expect(panel()).toEqual({ visible: false, maximized: false });
    expect(panelElement()?.hasAttribute("inert")).toBe(true);
    expect(
      screen.getByText("note twigo://prod-eu/note/a").closest("[inert]"),
    ).toBeNull();
  },
);

test.each(CLOSERS)(
  "closing the panel's last editor by %s gives the focus back to the element that held it before the panel took it",
  async (_gesture, close) => {
    const { workbench, editors, panel } = await mounted();
    act(() => {
      editors.open("twigo://prod-eu/note/a");
    });
    const before = document.body.appendChild(document.createElement("button"));
    act(() => {
      before.focus();
    });
    act(() => {
      editors.open("twigo://prod-eu/session/x");
    });
    const held = panelElement()?.querySelector<HTMLElement>("p");
    held?.setAttribute("tabindex", "-1");
    act(() => {
      held?.focus();
    });
    await close(workbench);
    expect(tabsIn("panel")).toEqual([]);
    expect(panel().visible).toBe(false);
    expect(document.activeElement).toBe(before);
    before.remove();
  },
);

test.each(["Backspace", "Delete"])(
  "%s on a focused tab of the editor area closes its editor as a gesture, which Reopen brings back",
  async (key) => {
    const { editors, space } = await mounted();
    act(() => {
      editors.open("twigo://prod-eu/note/a");
      editors.open("twigo://prod-eu/note/b");
    });
    fireEvent.keyDown(tabOf("twigo://prod-eu/note/a"), { key });
    expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/b"]);
    expect(editors.lastClosed(space())).toBe("twigo://prod-eu/note/a");
    act(() => {
      editors.reopen(space());
    });
    expect(tabsIn("editor").sort()).toEqual([
      "twigo://prod-eu/note/a",
      "twigo://prod-eu/note/b",
    ]);
  },
);

test.each([
  ["Delete", "twigo://prod-eu/terminal/x", "twigo://prod-eu/terminal/y"],
  ["Backspace", "twigo://prod-eu/terminal/y", "twigo://prod-eu/terminal/z"],
  ["Delete", "twigo://prod-eu/terminal/z", "twigo://prod-eu/terminal/y"],
])(
  "%s on the tab of %s, with others open, keeps the focus in the strip on %s",
  async (key, closed, neighbour) => {
    const { workbench, editors } = await mounted();
    withTerminal(workbench);
    act(() => {
      editors.open("twigo://prod-eu/terminal/x");
      editors.open("twigo://prod-eu/terminal/y");
      editors.open("twigo://prod-eu/terminal/z");
    });
    act(() => {
      tabOf(closed).focus();
    });
    fireEvent.keyDown(tabOf(closed), { key });
    expect(tabsIn("panel")).not.toContain(closed);
    expect(document.activeElement).toBe(tabOf(neighbour));
  },
);

test("Reopen Closed Editor brings back an editor of the editor area, closed by its tab's X", async () => {
  const { editors } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/note/b");
  });
  click(
    within(tabOf("twigo://prod-eu/note/a")).getByRole("button", {
      name: "Close a",
    }),
  );
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/b"]);
  fireEvent.keyDown(document.body, {
    code: "KeyT",
    key: "t",
    metaKey: true,
    shiftKey: true,
  });
  expect(tabsIn("editor").sort()).toEqual([
    "twigo://prod-eu/note/a",
    "twigo://prod-eu/note/b",
  ]);
  expect(editors.active).toBe("twigo://prod-eu/note/a");
});

test("Reopen Closed Editor brings back the active space's last closed editor, not the one closed last anywhere", async () => {
  const { workbench, editors, space } = await mounted();
  workbench.editors.register({
    kind: "tied",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>tied {uri}</p>,
  });
  const first = space();
  const reopen = () =>
    act(() =>
      workbench.commands.execute(
        "workbench.action.reopenClosedEditor",
        workbench.keys.lookup(null),
      ),
    );
  act(() => {
    editors.open(`twigo://${first}/tied/a`);
  });
  act(() => {
    editors.dismiss(`twigo://${first}/tied/a`);
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo://staging/tied/b");
  });
  act(() => {
    editors.dismiss("twigo://staging/tied/b");
  });
  act(() => {
    workbench.spaces.select(first);
  });
  await reopen();
  expect(tabsIn("panel")).toEqual([`twigo://${first}/tied/a`]);
  act(() => {
    workbench.spaces.select("staging");
  });
  await reopen();
  expect(tabsIn("panel")).toEqual(["twigo://staging/tied/b"]);
});

test("Close Editor does not close an editor that an empty maximized panel covers", async () => {
  const { workbench, editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/session/x");
  });
  await act(() => maximize(workbench));
  act(() => {
    editors.close("twigo://prod-eu/session/x");
  });
  expect(tabsIn("panel")).toEqual([]);
  expect(panel()).toEqual({ visible: true, maximized: true });
  fireEvent.keyDown(document.body, { code: "KeyW", key: "w", metaKey: true });
  expect(tabsIn("editor")).toEqual(["twigo://prod-eu/note/a"]);
  expect(panel()).toEqual({ visible: true, maximized: true });
});

test("closing one of the panel's editors leaves the panel", async () => {
  const { editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
    editors.open("twigo://prod-eu/session/y");
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/session/x");
  });
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/y"]);
  expect(panel().visible).toBe(true);
});

test("closing the last editor of the editor area leaves the panel", async () => {
  const { editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/note/a");
    editors.open("twigo://prod-eu/session/x");
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/note/a");
  });
  expect(panel().visible).toBe(true);
});

test("a close the app makes leaves the panel, and the focus where it is", async () => {
  const { workbench, editors, panel } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/field/a").focus();
  });
  act(() => {
    editors.close("twigo://prod-eu/input/x");
  });
  expect(tabsIn("panel")).toEqual([]);
  expect(panel().visible).toBe(true);
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

test("a space that gives way, and an editor moved to another group, hide nothing", async () => {
  const { workbench, editors, space, panel } = await mounted();
  withFields(workbench);
  const first = space();
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
    editors.open("twigo://prod-eu/input/y");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/y").focus();
  });
  act(() => {
    editors.moveActive("right", "panel");
  });
  expect(panel().visible).toBe(true);
  expect(panelElement()?.contains(document.activeElement)).toBe(true);
  const other = workbench.spaces.list.find((each) => each.id !== first);
  if (!other) throw new Error("the fake lists one space");
  act(() => {
    workbench.spaces.select(other.id);
  });
  expect(workbench.spaces.state(first).parts.panel.visible).toBe(true);
  act(() => {
    workbench.spaces.select(first);
  });
  expect(tabsIn("panel").sort()).toEqual([
    "twigo://prod-eu/input/x",
    "twigo://prod-eu/input/y",
  ]);
  expect(panel().visible).toBe(true);
});

test("hiding the panel by its last close gives the focus back to the element that held it before the panel took it", async () => {
  const { workbench, editors, panel } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  const before = document.body.appendChild(document.createElement("button"));
  act(() => {
    before.focus();
  });
  act(() => {
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/input/x"),
  );
  act(() => {
    editors.dismiss("twigo://prod-eu/input/x");
  });
  expect(panel().visible).toBe(false);
  expect(document.activeElement).toBe(before);
  before.remove();
});

test("it goes to the editor area's active editor when that element cannot take the focus", async () => {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  const before = document.body.appendChild(document.createElement("button"));
  act(() => {
    before.focus();
  });
  act(() => {
    editors.open("twigo://prod-eu/input/x");
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  before.remove();
  act(() => {
    editors.dismiss("twigo://prod-eu/input/x");
  });
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );
});

const LAYER_MARKUP: readonly [string, Record<string, string>][] = [
  ["a dialog", { role: "dialog" }],
  ["an alert dialog", { role: "alertdialog" }],
  ["a menu", { role: "menu" }],
  ["a toast", { "data-sonner-toaster": "" }],
  ["quick access", { "data-slot": "quick-input" }],
];

async function dismissedAfterFocusIn(attributes: Record<string, string>) {
  const { workbench, editors } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
  });
  const before = document.body.appendChild(document.createElement("button"));
  act(() => {
    before.focus();
  });
  act(() => {
    editors.open("twigo://prod-eu/input/x");
  });
  const layer = document.body.appendChild(document.createElement("div"));
  for (const [name, value] of Object.entries(attributes)) {
    layer.setAttribute(name, value);
  }
  const field = layer.appendChild(document.createElement("input"));
  act(() => {
    field.focus();
  });
  act(() => {
    screen.getByLabelText("twigo://prod-eu/input/x").focus();
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/input/x");
  });
  return { before, field, layer };
}

test.each(LAYER_MARKUP)(
  "a focus that %s took is not where the focus goes back to",
  async (_layer, attributes) => {
    const { before, layer } = await dismissedAfterFocusIn(attributes);
    expect(document.activeElement).toBe(before);
    before.remove();
    layer.remove();
  },
);

test("a focus in dockview's floating group, which is a dialog by role, is where the focus goes back to", async () => {
  const { before, field, layer } = await dismissedAfterFocusIn({
    role: "dialog",
    class: "dv-resize-container",
  });
  expect(document.activeElement).toBe(field);
  before.remove();
  layer.remove();
});

test("a focus that is elsewhere stays where it is when the panel hides", async () => {
  const { workbench, editors, panel } = await mounted();
  withFields(workbench);
  act(() => {
    editors.open("twigo://prod-eu/field/a");
    editors.open("twigo://prod-eu/input/x");
  });
  const outside = document.body.appendChild(document.createElement("input"));
  act(() => {
    outside.focus();
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/input/x");
  });
  expect(panel().visible).toBe(false);
  expect(document.activeElement).toBe(outside);
  outside.remove();
});

test("a hidden panel with an editor in it is shown again by opening it, and the editor is still there", async () => {
  const { workbench, editors, panel } = await mounted();
  act(() => {
    editors.open("twigo://prod-eu/session/x");
    editors.open("twigo://prod-eu/session/y");
  });
  act(() => {
    workbench.spaces.setPart(workbench.spaces.active?.id ?? "", "panel", {
      visible: false,
    });
  });
  expect(tabsIn("panel").sort()).toEqual([
    "twigo://prod-eu/session/x",
    "twigo://prod-eu/session/y",
  ]);
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  expect(panel().visible).toBe(true);
  expect(editors.activeIn("panel")).toBe("twigo://prod-eu/session/x");
});

function emptyPanel() {
  return within(panelElement() as HTMLElement);
}

test("an empty panel shown on purpose keeps its strip with Hide, and names the space with what it offers", async () => {
  const { workbench, editors, space } = await mounted();
  workbench.commands.register({
    id: "test.start",
    title: "Start Something",
    category: "Test",
    run: () => undefined,
  });
  workbench.menus.append("panel/empty", { command: "test.start", order: 0 });
  act(() => {
    editors.open("twigo://prod-eu/session/x");
  });
  act(() => {
    editors.dismiss("twigo://prod-eu/session/x");
  });
  await act(() =>
    workbench.commands.execute(
      "workbench.action.togglePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(workbench.spaces.state(space()).parts.panel.visible).toBe(true);
  const contexts = workbench.spaces.active?.contexts.join(" + ") ?? "";
  expect(emptyPanel().getByText(`No sessions in ${contexts}`)).toBeTruthy();
  expect(
    emptyPanel().getByRole("button", { name: "Start Something" }),
  ).toBeTruthy();
  expect(emptyPanel().getByRole("button", { name: "Hide Panel" })).toBeTruthy();
  expect(
    emptyPanel().queryByRole("button", { name: "Maximize Panel Size" }),
  ).toBeNull();
});

test("a panel that never held an editor, and one restored empty, keep their strip with Hide", async () => {
  const { workbench, space } = await mounted();
  await act(() =>
    workbench.commands.execute(
      "workbench.action.togglePanel",
      workbench.keys.lookup(null),
    ),
  );
  expect(workbench.spaces.state(space()).parts.panel.visible).toBe(true);
  expect(emptyPanel().getByRole("button", { name: "Hide Panel" })).toBeTruthy();
  await act(() => Promise.resolve());
  cleanup();
  render(<WorkbenchView workbench={workbench} />);
  expect(emptyPanel().getByRole("button", { name: "Hide Panel" })).toBeTruthy();
  act(() => {
    workbench.editors.open("twigo://prod-eu/session/x");
  });
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
  expect(
    document.querySelectorAll('[aria-label="Panel"] .dv-groupview'),
  ).toHaveLength(1);
});

test("an editor closed for a space whose dock is not shown closes when it mounts, and the panel stays", async () => {
  const { workbench, editors } = await mounted();
  workbench.editors.register({
    kind: "tied",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>tied {uri}</p>,
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    editors.open("twigo://staging/tied/a");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  act(() => {
    editors.close("twigo://staging/tied/a");
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(tabsIn("panel")).toEqual([]);
  expect(workbench.spaces.state("staging").parts.panel.visible).toBe(true);
});
