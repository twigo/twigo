export type Platform = "mac" | "linux" | "win";

/** The key of a chord: a character the layout types, or a physical key by its `KeyboardEvent.code`. */
export type Key = { readonly character: string } | { readonly code: string };

/** A key as a binding names it: `mod+shift+k`, before the keyboard layout. */
export interface Chord {
  readonly ctrl: boolean;
  readonly shift: boolean;
  readonly alt: boolean;
  readonly meta: boolean;
  readonly key: Key;
}

export type KeySyntaxKind = "no-key" | "unknown-key";

export class KeySyntaxError extends Error {
  constructor(
    readonly source: string,
    readonly kind: KeySyntaxKind,
    reason: string,
  ) {
    super(`${reason} in "${source}"`);
    this.name = "KeySyntaxError";
  }
}

const NUMPAD: readonly (readonly [string, string])[] = [
  ["numpad_add", "NumpadAdd"],
  ["numpad_subtract", "NumpadSubtract"],
  ["numpad_multiply", "NumpadMultiply"],
  ["numpad_divide", "NumpadDivide"],
  ["numpad_decimal", "NumpadDecimal"],
];

/** The names a binding writes for keys with no character, and the `KeyboardEvent.code` they sit on, whatever the layout. */
export const NAMED_KEYS: ReadonlyMap<string, string> = new Map([
  ["enter", "Enter"],
  ["escape", "Escape"],
  ["tab", "Tab"],
  ["space", "Space"],
  ["backspace", "Backspace"],
  ["delete", "Delete"],
  ["insert", "Insert"],
  ["home", "Home"],
  ["end", "End"],
  ["pageup", "PageUp"],
  ["pagedown", "PageDown"],
  ["up", "ArrowUp"],
  ["down", "ArrowDown"],
  ["left", "ArrowLeft"],
  ["right", "ArrowRight"],
  ...Array.from(
    { length: 10 },
    (_, digit) => [`numpad${String(digit)}`, `Numpad${String(digit)}`] as const,
  ),
  ...NUMPAD,
  ...Array.from(
    { length: 24 },
    (_, index) => [`f${index + 1}`, `F${index + 1}`] as const,
  ),
]);

/**
 * The codes `[Code]` names, by VS Code's names for them (ScanCode in
 * keyCodes.ts at 1.144.0): text, editing, navigation, function and numpad
 * keys, and not the media, browser, launch, power and IME keys.
 */
export const PHYSICAL_KEYS: ReadonlyMap<string, string> = new Map(
  [
    ...Array.from(
      { length: 26 },
      (_, at) => `Key${String.fromCharCode(65 + at)}`,
    ),
    ...Array.from({ length: 10 }, (_, digit) => `Digit${String(digit)}`),
    ...[
      "Minus Equal BracketLeft BracketRight Backslash Semicolon Quote",
      "Backquote Comma Period Slash IntlBackslash IntlRo IntlYen",
      "Enter Escape Backspace Tab Space Insert Delete Home End PageUp PageDown",
      "ArrowUp ArrowDown ArrowLeft ArrowRight ContextMenu PrintScreen",
      "ScrollLock Pause NumLock",
      "NumpadAdd NumpadSubtract NumpadMultiply NumpadDivide NumpadDecimal",
      "NumpadEnter NumpadEqual NumpadComma",
    ].flatMap((line) => line.split(" ")),
    ...Array.from({ length: 10 }, (_, digit) => `Numpad${String(digit)}`),
    ...Array.from({ length: 24 }, (_, at) => `F${String(at + 1)}`),
  ].map((code) => [code.toLowerCase(), code]),
);

const MODIFIER = /^(mod|ctrl|shift|alt|cmd|meta|win)\+/;
const PHYSICAL = /^\[([^\]]+)\]$/;

/**
 * Parses chords separated by spaces (`mod+k mod+s`), as in VS Code's
 * `keybindings.json`: modifiers are prefixes and the rest of a chord is its
 * key, so `mod++` is Cmd or Ctrl and `+`. `mod` is Cmd on macOS and Ctrl
 * elsewhere; `cmd`, `meta` and `win` name the same key. The key is a
 * character, a name (`enter`, `f5`, `numpad_add`) or a physical key,
 * `[Backquote]`.
 */
export function parseKeys(
  source: string,
  platform: Platform,
): readonly [Chord, ...Chord[]] {
  const [first = "", ...rest] = source.trim().toLowerCase().split(/\s+/);
  return [
    parseChord(first, source, platform),
    ...rest.map((part) => parseChord(part, source, platform)),
  ];
}

function parseChord(part: string, source: string, platform: Platform): Chord {
  const chord = { ctrl: false, shift: false, alt: false, meta: false };
  let rest = part;
  for (let found = MODIFIER.exec(rest); found; found = MODIFIER.exec(rest)) {
    const modifier = found[1];
    if (modifier === "mod") chord[platform === "mac" ? "meta" : "ctrl"] = true;
    else if (
      modifier === "ctrl" ||
      modifier === "shift" ||
      modifier === "alt"
    ) {
      chord[modifier] = true;
    } else chord.meta = true;
    rest = rest.slice(found[0].length);
  }
  if (rest === "") {
    throw new KeySyntaxError(source, "no-key", `no key in "${part}"`);
  }
  const physical = PHYSICAL.exec(rest)?.[1];
  const code =
    physical === undefined ? NAMED_KEYS.get(rest) : PHYSICAL_KEYS.get(physical);
  if (code !== undefined) return { ...chord, key: { code } };
  if (physical === undefined && rest.length === 1) {
    return { ...chord, key: { character: rest } };
  }
  throw new KeySyntaxError(source, "unknown-key", `unknown key "${rest}"`);
}
