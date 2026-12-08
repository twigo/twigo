import { expect, test } from "vitest";
import type { KeyboardLayout } from "@twigo/protocol";
import dvorak from "../../../../crates/twigo-keyboard/layouts/dvorak.json";
import french from "../../../../crates/twigo-keyboard/layouts/french.json";
import german from "../../../../crates/twigo-keyboard/layouts/german.json";
import ukrainian from "../../../../crates/twigo-keyboard/layouts/ukrainian.json";
import us from "../../../../crates/twigo-keyboard/layouts/us.json";
import { parseKeys, type Platform } from "./chord";
import { isBare, KeyboardMapper } from "./mapper";

const LAYOUTS: Record<string, KeyboardLayout> = {
  us,
  german,
  french,
  ukrainian,
  dvorak,
};

function mapped(layout: string, keys: string, platform: Platform = "mac") {
  const layoutData = LAYOUTS[layout];
  if (!layoutData) throw new Error(`no layout ${layout}`);
  const mapper = new KeyboardMapper(layoutData, platform);
  const [chord] = parseKeys(keys, platform);
  const press = mapper.press(chord);
  if (!press) return undefined;
  return { code: press.code, shift: press.shift, label: mapper.label(press) };
}

test.each([
  ["german", "mod+z", "KeyY", false, "⌘Z"],
  ["german", "mod+y", "KeyZ", false, "⌘Y"],
  ["french", "mod+a", "KeyQ", false, "⌘A"],
  ["french", "mod+q", "KeyA", false, "⌘Q"],
  ["dvorak", "mod+k", "KeyV", false, "⌘K"],
  ["dvorak", "mod+t", "KeyK", false, "⌘T"],
  ["ukrainian", "mod+k", "KeyK", false, "⌘K"],
  ["ukrainian", "mod+shift+p", "KeyP", true, "⇧⌘P"],
  ["french", "mod+1", "Digit1", false, "⌘1"],
  ["german", "mod+/", "Digit7", true, "⇧⌘7"],
  ["dvorak", "mod+/", "BracketLeft", false, "⌘/"],
  ["us", "shift+/", "Slash", true, "⇧/"],
  ["us", "?", "Slash", true, "⇧/"],
  ["french", "mod+enter", "Enter", false, "⌘↩"],
])("%s: %s → %s", (layout, keys, code, shift, label) => {
  expect(mapped(layout, keys)).toEqual({ code, shift, label });
});

test("labels on Linux spell the modifiers out", () => {
  expect(mapped("german", "ctrl+shift+z", "linux")?.label).toBe("Ctrl+Shift+Z");
  expect(mapped("us", "meta+escape", "linux")?.label).toBe("Super+Esc");
});

test.each([
  ["us", "mod+k", "mac", "Meta+K"],
  ["us", "mod+k", "linux", "Control+K"],
  ["us", "ctrl+alt+shift+meta+j", "linux", "Control+Alt+Shift+Meta+J"],
  ["us", "mod+backspace", "mac", "Meta+Backspace"],
  ["us", "alt+space", "linux", "Alt+Space"],
  ["us", "mod+f5", "mac", "Meta+F5"],
  ["german", "mod+z", "mac", "Meta+Z"],
  ["german", "mod+/", "mac", "Shift+Meta+7"],
  ["us", "mod+numpad_add", "mac", undefined],
])(
  "%s: %s on %s says %s to aria-keyshortcuts",
  (layout, keys, platform, aria) => {
    const layoutData = LAYOUTS[layout];
    if (!layoutData) throw new Error(`no layout ${layout}`);
    const mapper = new KeyboardMapper(layoutData, platform as Platform);
    const [chord] = parseKeys(keys, platform as Platform);
    const press = mapper.press(chord);
    expect(press && mapper.shortcut(press)).toBe(aria);
  },
);

test("a character no key types, not even on the US layout, has no press", () => {
  expect(mapped("us", "mod+é")).toBeUndefined();
});

test("bare presses are the keys that type or move the caret, without Ctrl, Alt or Cmd", () => {
  const mapper = new KeyboardMapper(us, "mac");
  const press = (keys: string) => {
    const [chord] = parseKeys(keys, "mac");
    const found = mapper.press(chord);
    if (!found) throw new Error(`no press for ${keys}`);
    return found;
  };
  expect(isBare(press("j"))).toBe(true);
  expect(isBare(press("shift+g"))).toBe(true);
  expect(isBare(press("space"))).toBe(true);
  for (const key of [
    "backspace",
    "delete",
    "enter",
    "tab",
    "shift+tab",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
  ]) {
    expect(isBare(press(key)), key).toBe(true);
  }
  for (const key of [
    "numpad0",
    "numpad5",
    "numpad_add",
    "numpad_subtract",
    "numpad_multiply",
    "numpad_divide",
    "numpad_decimal",
    "[NumpadEnter]",
    "[NumpadEqual]",
    "[NumpadComma]",
  ]) {
    expect(isBare(press(key)), key).toBe(true);
  }
  expect(isBare(press("mod+numpad5"))).toBe(false);
  expect(isBare(press("[NumLock]"))).toBe(false);
  expect(isBare(press("escape"))).toBe(false);
  expect(isBare(press("f5"))).toBe(false);
  expect(isBare(press("mod+j"))).toBe(false);
  expect(isBare(press("alt+j"))).toBe(false);
});

test.each([
  ["mod+b", "Cmd+B"],
  ["mod+shift+p", "Shift+Cmd+P"],
  ["mod+alt+b", "Alt+Cmd+B"],
  ["mod+1", "Cmd+1"],
  ["mod+\\", "Cmd+\\"],
  ["mod+?", "Shift+Cmd+/"],
  ["mod++", "Shift+Cmd+="],
  ["mod+=", "Cmd+="],
  ["mod+enter", "Cmd+Enter"],
  ["f24", "F24"],
  ["mod+numpad0", "Cmd+Numpad0"],
  ["mod+numpad9", "Cmd+Numpad9"],
  ["mod+numpad_add", "Cmd+NumpadAdd"],
  ["mod+numpad_subtract", "Cmd+NumpadSubtract"],
  ["mod+numpad_multiply", "Cmd+NumpadMultiply"],
  ["mod+numpad_divide", "Cmd+NumpadDivide"],
  ["mod+numpad_decimal", "Cmd+NumpadDecimal"],
  ["ctrl+[Backquote]", "Ctrl+Backquote"],
  ["ctrl+shift+[Backquote]", "Ctrl+Shift+Backquote"],
  ["mod+[KeyK]", "Cmd+KeyK"],
  ["[Enter]", "Enter"],
  ["mod+[IntlBackslash]", undefined],
  ["mod+[NumLock]", undefined],
  ["mod+[NumpadEnter]", undefined],
  ["mod+é", undefined],
] as const)("%s is the accelerator %s on the US layout", (keys, expected) => {
  const mapper = new KeyboardMapper(us, "mac");
  const [chord] = parseKeys(keys, "mac");
  expect(mapper.accelerator(chord)).toBe(expected);
});
