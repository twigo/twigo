import { expect, test } from "vitest";
import { fileOf, userFileKeys } from "./keys";

test("an address is a user file only if it is one of the two pages", () => {
  expect(fileOf("twigo:///settings")).toBe("settings");
  expect(fileOf("twigo:///keybindings")).toBe("keybindings");
  expect(fileOf("twigo:///about")).toBeUndefined();
  expect(fileOf("twigo://space-1/settings")).toBeUndefined();
  expect(fileOf("not an address")).toBeUndefined();
});

test("the keys are the file's state, and unset for no file", () => {
  const files = {
    dirty: (file: string) => file === "settings",
    changed: (file: string) => file === "keybindings",
  };
  expect(userFileKeys(files, "settings")).toEqual({
    "userFile.dirty": true,
    "userFile.changed": false,
  });
  expect(userFileKeys(files, "keybindings")).toEqual({
    "userFile.dirty": false,
    "userFile.changed": true,
  });
  expect(userFileKeys(files, undefined)).toEqual({
    "userFile.dirty": undefined,
    "userFile.changed": undefined,
  });
});
