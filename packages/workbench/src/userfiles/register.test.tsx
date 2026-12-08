import { act } from "@testing-library/react";
import { IpcError, type UserFile } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import { afterEach, expect, test, vi } from "vitest";
import { testWorkbench } from "../fake";
import { overlay } from "../contextkey/overlay";
import type { MenuId } from "../commands/menus";
import { pageAddress } from "../editors/address";
import type { Workbench } from "../services";
import { userFileKeys } from "./keys";
import {
  DISCARD_USER_FILE,
  KEEP_MINE_USER_FILE,
  OPEN_KEYBINDINGS_JSON,
  OPEN_SETTINGS_JSON,
  RELOAD_USER_FILE,
  SAVE_USER_FILE,
} from "./ids";

afterEach(() => {
  vi.restoreAllMocks();
});

const SETTINGS = "twigo:///settings";
const KEYBINDINGS = "twigo:///keybindings";

function actionsOf(workbench: Workbench, menu: MenuId, file: UserFile) {
  const lookup = overlay(
    workbench.keys.lookup(null),
    userFileKeys(workbench.userFiles, file),
  );
  return workbench.actions(menu, lookup, { uri: pageAddress(file) }).flat();
}

async function setup() {
  const fake = createFake();
  fake.reply("user_file_watch", (file, stream) => {
    stream.push({ file, text: `{"${file}": 1}`, version: `v-${file}` });
    return null;
  });
  const workbench = await testWorkbench(fake);
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const run = (command: string, args?: unknown) =>
    act(() =>
      workbench.commands.execute(command, workbench.keys.lookup(null), args),
    );
  return { fake, workbench, open, run };
}

test("each file opens as the page of its address, in the palette as VS Code names it", async () => {
  const { workbench, open, run } = await setup();
  expect(workbench.spaces.active).toBeDefined();
  await run(OPEN_SETTINGS_JSON);
  await run(OPEN_KEYBINDINGS_JSON);
  expect(open.mock.calls).toEqual([[SETTINGS], [KEYBINDINGS]]);
  expect(workbench.commands.get(OPEN_SETTINGS_JSON)).toMatchObject({
    title: "Open Settings (JSON)",
    category: "Preferences",
  });
  expect(workbench.commands.get(OPEN_KEYBINDINGS_JSON)?.title).toBe(
    "Open Keyboard Shortcuts (JSON)",
  );
});

test("with no space open the command says it needs one and offers to show the file", async () => {
  const warning = vi.spyOn(notify, "warning");
  const { fake, workbench, open, run } = await setup();
  fake.reply("user_file_reveal", null);
  vi.spyOn(workbench.spaces, "active", "get").mockReturnValue(undefined);
  await run(OPEN_KEYBINDINGS_JSON);
  expect(open).not.toHaveBeenCalled();
  expect(warning).toHaveBeenCalledTimes(1);
  const [message, options] = warning.mock.calls[0] ?? [];
  expect(message).toBe(
    "Open Keyboard Shortcuts (JSON) needs a space, since it opens as a tab.",
  );
  expect(options?.action?.label).toBe("Reveal Keyboard Shortcuts File");
  await act(async () => {
    options?.action?.run();
    await Promise.resolve();
  });
  expect(fake.requests("user_file_reveal")).toEqual(["keybindings"]);
});

test("the toolbar offers Save and Discard Changes for unsaved text and the bar offers Reload and Keep mine for a file that changed, each acting on its own file", async () => {
  const { fake, workbench } = await setup();
  fake.reply("user_file_save", { version: "v-saved" });
  const { userFiles } = workbench;
  await act(() => userFiles.follow("settings"));
  await act(() => userFiles.follow("keybindings"));
  const labels = (
    menu: "userFile/toolbar" | "userFile/changed",
    file: UserFile,
  ) => actionsOf(workbench, menu, file).map(({ label }) => label);
  const press = async (
    menu: "userFile/toolbar" | "userFile/changed",
    file: UserFile,
    label: string,
  ) => {
    const action = actionsOf(workbench, menu, file).find(
      (each) => each.label === label,
    );
    expect(action?.disabled).not.toBe(true);
    await act(async () => {
      action?.run();
      await Promise.resolve();
    });
  };
  expect(labels("userFile/toolbar", "settings")).toEqual(["Reveal File"]);

  userFiles.edit("settings", "mine");
  userFiles.edit("keybindings", "other");
  expect(labels("userFile/toolbar", "settings")).toEqual([
    "Save",
    "Discard Changes",
    "Reveal File",
  ]);
  await press("userFile/toolbar", "settings", "Save");
  expect(fake.requests("user_file_save")).toEqual([
    { file: "settings", text: "mine", base: "v-settings" },
  ]);
  expect(userFiles.dirty("settings")).toBe(false);

  await press("userFile/toolbar", "keybindings", "Discard Changes");
  expect(userFiles.dirty("keybindings")).toBe(false);

  expect(
    actionsOf(workbench, "userFile/changed", "keybindings").map(
      ({ disabled }) => disabled,
    ),
  ).toEqual([true, true]);
  userFiles.edit("keybindings", "again");
  act(() => {
    fake
      .streams("user_file_watch")[1]
      ?.push({ file: "keybindings", text: "[]", version: "v-new" });
  });
  expect(labels("userFile/changed", "keybindings")).toEqual([
    "Reload",
    "Keep mine",
  ]);
  await press("userFile/changed", "keybindings", "Keep mine");
  expect(userFiles.text("keybindings")).toBe("again");
  expect(userFiles.changed("keybindings")).toBe(false);
});

test("each command that works on a file gives its editor the focus again, also when it fails, since the button that ran it is gone or is not the editor", async () => {
  const { fake, workbench, run } = await setup();
  const { userFiles } = workbench;
  await act(() => userFiles.follow("settings"));
  const focus = vi.spyOn(userFiles, "focus");
  fake.reply("user_file_save", () => {
    throw new IpcError("user-file.changed", "changed on disk");
  });
  vi.spyOn(workbench.editors, "active", "get").mockReturnValue(SETTINGS);
  act(() => {
    userFiles.edit("settings", "mine");
  });
  const report = vi.spyOn(workbench, "report");
  await run(SAVE_USER_FILE, { uri: SETTINGS });
  expect(report.mock.calls[0]?.[0]).toMatchObject({
    code: "user-file.changed",
  });
  await run(DISCARD_USER_FILE, { uri: SETTINGS });
  expect(focus.mock.calls).toEqual([["settings"], ["settings"]]);
});

test("the keys follow the active editor and its file, and Save is bound to mod+s only in the editor, where the text is unsaved", async () => {
  const { workbench, fake } = await setup();
  const { userFiles, keys, editors, keybindings } = workbench;
  await act(() => userFiles.follow("settings"));
  const lookup = () => keys.lookup(null);
  const mod = () =>
    keybindings.softDispatch(
      new KeyboardEvent("keydown", {
        code: "KeyS",
        metaKey: true,
        cancelable: true,
      }),
    )?.resolution;
  const saves = () => {
    const resolution = mod();
    return (
      resolution?.kind === "command" &&
      resolution.binding.command === SAVE_USER_FILE
    );
  };
  keys.set("editorFocus", true);
  expect(lookup()("userFile.dirty")).toBeUndefined();

  vi.spyOn(editors, "active", "get").mockReturnValue(SETTINGS);
  act(() => {
    editors.changes.emit();
  });
  expect(lookup()("userFile.dirty")).toBe(false);
  expect(saves()).toBe(false);
  act(() => {
    userFiles.edit("settings", "mine");
  });
  expect(lookup()("userFile.dirty")).toBe(true);
  expect(lookup()("userFile.changed")).toBe(false);
  expect(saves()).toBe(true);
  keys.set("editorFocus", false);
  expect(saves()).toBe(false);
  keys.set("editorFocus", true);

  act(() => {
    fake
      .stream("user_file_watch")
      .push({ file: "settings", text: "other", version: "v-new" });
  });
  expect(lookup()("userFile.changed")).toBe(true);
});

test("Save and Discard Changes are in the palette only for unsaved text, and Reload and Keep mine only for a changed file", async () => {
  const { workbench } = await setup();
  const { userFiles, menus, keys, editors } = workbench;
  await act(() => userFiles.follow("settings"));
  vi.spyOn(editors, "active", "get").mockReturnValue(SETTINGS);
  act(() => {
    editors.changes.emit();
  });
  const shown = () =>
    [
      SAVE_USER_FILE,
      DISCARD_USER_FILE,
      RELOAD_USER_FILE,
      KEEP_MINE_USER_FILE,
    ].filter((id) => menus.shows("commandPalette", id, keys.lookup(null)));
  expect(shown()).toEqual([]);
  act(() => {
    userFiles.edit("settings", "mine");
  });
  expect(shown()).toEqual([SAVE_USER_FILE, DISCARD_USER_FILE]);
});
