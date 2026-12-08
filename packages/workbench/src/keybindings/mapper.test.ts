import { expect, test } from "vitest";
import type { KeyboardLayout } from "@twigo/protocol";
import dvorak from "../../../../crates/twigo-keyboard/layouts/dvorak.json";
import french from "../../../../crates/twigo-keyboard/layouts/french.json";
import german from "../../../../crates/twigo-keyboard/layouts/german.json";
import ukrainian from "../../../../crates/twigo-keyboard/layouts/ukrainian.json";
import us from "../../../../crates/twigo-keyboard/layouts/us.json";
import { parseKeys, type Platform } from "./chord";
import { isBare, KeyboardMapper, pressId } from "./mapper";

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

test("the terminal's keys, by physical key, collide with no other built-in key on any recorded layout", () => {
  const keys = [
    "ctrl+[Backquote]",
    "ctrl+shift+[Backquote]",
    "mod+\\",
    "mod+shift+\\",
    "mod+b",
    "mod+j",
    "mod+alt+b",
  ];
  for (const [name, layout] of Object.entries(LAYOUTS)) {
    for (const platform of ["mac", "linux", "win"] as const) {
      const mapper = new KeyboardMapper(layout, platform);
      const presses = keys.map((key) => {
        const [chord] = parseKeys(key, platform);
        const press = mapper.press(chord);
        if (!press) throw new Error(`${name}: no press for ${key}`);
        return pressId(press);
      });
      expect(new Set(presses).size, `${name} on ${platform}`).toBe(keys.length);
    }
  }
});

test.each([
  ["mod+b", "mac", "Cmd+B"],
  ["mod+b", "linux", "Ctrl+B"],
  ["mod+shift+p", "mac", "Shift+Cmd+P"],
  ["mod+alt+b", "mac", "Alt+Cmd+B"],
  ["mod+1", "mac", "Cmd+1"],
  ["mod+\\", "mac", "Cmd+\\"],
  ["mod+?", "mac", "Shift+Cmd+/"],
  ["mod++", "mac", "Shift+Cmd+="],
  ["mod+=", "mac", "Cmd+="],
  ["mod+enter", "mac", "Cmd+Enter"],
  ["ctrl+f5", "linux", "Ctrl+F5"],
  ["f24", "mac", "F24"],
  ["meta+up", "linux", "Super+ArrowUp"],
  ["mod+numpad0", "mac", "Cmd+Numpad0"],
  ["mod+numpad9", "mac", "Cmd+Numpad9"],
  ["mod+numpad_add", "mac", "Cmd+NumpadAdd"],
  ["mod+numpad_subtract", "mac", "Cmd+NumpadSubtract"],
  ["mod+numpad_multiply", "mac", "Cmd+NumpadMultiply"],
  ["mod+numpad_divide", "mac", "Cmd+NumpadDivide"],
  ["mod+numpad_decimal", "mac", "Cmd+NumpadDecimal"],
  ["ctrl+[Backquote]", "mac", "Ctrl+Backquote"],
  ["ctrl+shift+[Backquote]", "mac", "Ctrl+Shift+Backquote"],
  ["mod+[KeyK]", "mac", "Cmd+KeyK"],
  ["[Enter]", "mac", "Enter"],
  ["mod+[IntlBackslash]", "mac", undefined],
  ["mod+[NumLock]", "mac", undefined],
  ["mod+[NumpadEnter]", "mac", undefined],
  ["mod+é", "mac", undefined],
] as const)(
  "%s on %s is the accelerator %s on the US layout",
  (keys, platform, expected) => {
    const mapper = new KeyboardMapper(us, platform);
    const [chord] = parseKeys(keys, platform);
    expect(mapper.accelerator(chord)).toBe(expected);
  },
);
