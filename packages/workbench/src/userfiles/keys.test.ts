import { expect, test } from "vitest";
import { fileOf, userFileKeys } from "./keys";

test("a tab's keys name its file and how its text stands", () => {
  const files = {
    dirty: (file: string) => file === "settings",
    changed: (file: string) => file === "keybindings",
    saving: (file: string) => file === "settings",
  };
  expect(userFileKeys(files, "settings")).toEqual({
    "userFile.name": "settings",
    "userFile.dirty": true,
    "userFile.changed": false,
    "userFile.saving": true,
  });
  expect(userFileKeys(files, "keybindings")).toEqual({
    "userFile.name": "keybindings",
    "userFile.dirty": false,
    "userFile.changed": true,
    "userFile.saving": false,
  });
});

test("only the name of one of the two files is a file", () => {
  expect(fileOf("settings")).toBe("settings");
  expect(fileOf("keybindings")).toBe("keybindings");
  expect(fileOf("about")).toBeUndefined();
  expect(fileOf(undefined)).toBeUndefined();
  expect(fileOf(true)).toBeUndefined();
});
