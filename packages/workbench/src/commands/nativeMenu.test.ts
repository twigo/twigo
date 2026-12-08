import { expect, test } from "vitest";
import german from "../../../../crates/twigo-keyboard/layouts/german.json";
import ukrainian from "../../../../crates/twigo-keyboard/layouts/ukrainian.json";
import { testWorkbench } from "../fake";
import { nativeMenus } from "./nativeMenu";

test("the menu bar lists the core's items, with accelerators only where the OS may take the key", async () => {
  const workbench = await testWorkbench();
  const menus = nativeMenus(workbench);
  expect(menus.map((menu) => menu.title)).toEqual([
    "File",
    "Edit",
    "View",
    "Go",
    "Window",
    "Help",
  ]);
  const view = menus.find((menu) => menu.title === "View");
  expect(
    view?.groups.map((group) =>
      group.map((item) => [item.title, item.accelerator]),
    ),
  ).toEqual([
    [
      ["Toggle Primary Side Bar", "Cmd+B"],
      ["Toggle Panel", "Cmd+J"],
      ["Toggle Secondary Side Bar", "Alt+Cmd+B"],
    ],
    [["Move View…", undefined]],
    [
      ["Keep Editor", undefined],
      ["Move Editor into New Group to the Right", "Cmd+\\"],
      ["Move Editor into New Group Below", undefined],
    ],
    [
      ["Zoom In", "Shift+Cmd+="],
      ["Zoom Out", "Cmd+-"],
      ["Reset Zoom", "Cmd+0"],
    ],
  ]);
  expect(menus.find((menu) => menu.title === "Edit")?.groups).toEqual([]);
});

test("a binding with a when keeps its key away from the menu", async () => {
  const workbench = await testWorkbench();
  workbench.keybindings.register("user", [
    {
      key: "mod+shift+m",
      command: "workbench.action.moveView",
      when: "listFocus",
    },
  ]);
  const view = nativeMenus(workbench).find((menu) => menu.title === "View");
  expect(view?.groups[1]).toEqual([
    {
      command: "workbench.action.moveView",
      title: "Move View…",
      accelerator: undefined,
    },
  ]);
});

test("a rule on a core key for a command that does not exist leaves the menu's accelerator", async () => {
  const workbench = await testWorkbench();
  workbench.keybindings.register("user", [
    { key: "mod+b", command: "typo.command" },
  ]);
  const view = nativeMenus(workbench).find((menu) => menu.title === "View");
  expect(view?.groups[0]?.[0]).toEqual({
    command: "workbench.action.toggleSidebarVisibility",
    title: "Toggle Primary Side Bar",
    accelerator: "Cmd+B",
  });
});

test("an item keeps no accelerator where the layout types another character on the key its binding fires on", async () => {
  const workbench = await testWorkbench();
  workbench.keybindings.setLayout(german);
  const view = nativeMenus(workbench).find((menu) => menu.title === "View");
  expect(
    view?.groups.flat().map((item) => [item.title, item.accelerator]),
  ).toEqual(
    expect.arrayContaining([
      ["Move Editor into New Group to the Right", undefined],
      ["Zoom In", undefined],
      ["Zoom Out", "Cmd+-"],
      ["Reset Zoom", "Cmd+0"],
    ]),
  );
  expect(workbench.keybindings.keysOf("workbench.action.zoomIn")?.label).toBe(
    "⌘+",
  );
});

test("an item keeps its accelerator where the layout types its character with ⌘ held", async () => {
  const workbench = await testWorkbench();
  workbench.keybindings.setLayout(ukrainian);
  const view = nativeMenus(workbench).find((menu) => menu.title === "View");
  expect(
    view?.groups.flat().map((item) => [item.title, item.accelerator]),
  ).toEqual(
    expect.arrayContaining([
      ["Toggle Primary Side Bar", "Cmd+B"],
      ["Toggle Panel", "Cmd+J"],
      ["Move Editor into New Group to the Right", "Cmd+\\"],
    ]),
  );
});
