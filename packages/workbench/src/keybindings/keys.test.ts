import { expect, test } from "vitest";
import type { KeyboardLayout } from "@twigo/protocol";
import dvorak from "../../../../crates/twigo-keyboard/layouts/dvorak.json";
import french from "../../../../crates/twigo-keyboard/layouts/french.json";
import german from "../../../../crates/twigo-keyboard/layouts/german.json";
import ukrainian from "../../../../crates/twigo-keyboard/layouts/ukrainian.json";
import us from "../../../../crates/twigo-keyboard/layouts/us.json";
import cases from "./key-cases.json";
import { KeySyntaxError, parseKeys, type Chord, type Platform } from "./chord";
import { KeyboardMapper, pressId } from "./mapper";

const LAYOUTS: Record<string, KeyboardLayout> = {
  us,
  german,
  french,
  ukrainian,
  dvorak,
};

function described(chord: Chord) {
  const mods = (["ctrl", "shift", "alt", "meta"] as const)
    .filter((modifier) => chord[modifier])
    .join("+");
  return { mods, ...chord.key };
}

test.each(cases.parse)("$key on $platform", (found) => {
  const parsed = () => parseKeys(found.key, found.platform as Platform);
  if ("error" in found) {
    expect(parsed).toThrow(
      expect.objectContaining({
        name: "KeySyntaxError",
        kind: found.error,
      }) as Error,
    );
    expect(parsed).toThrow(KeySyntaxError);
  } else {
    expect(parsed().map(described)).toEqual(found.chords);
  }
});

test.each(
  cases.layouts.flatMap(({ layout, platform, keys }) =>
    keys.map((row) => ({ layout, platform, row })),
  ),
)("$layout on $platform: $row.0", ({ layout, platform, row }) => {
  const [key, press, label, shortcut, accelerator] = row;
  const data = LAYOUTS[layout];
  if (!data) throw new Error(`no layout ${layout}`);
  const mapper = new KeyboardMapper(data, platform as Platform);
  const [chord] = parseKeys(String(key), platform as Platform);
  const found = mapper.press(chord);
  expect(found && pressId(found)).toBe(press ?? undefined);
  expect(found && mapper.label(found)).toBe(label ?? undefined);
  expect(found && mapper.shortcut(found)).toBe(shortcut ?? undefined);
  if (platform === "mac") {
    expect(mapper.accelerator(chord)).toBe(accelerator ?? undefined);
  }
});
