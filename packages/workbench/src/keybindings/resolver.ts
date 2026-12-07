import { covers } from "../contextkey/implication";
import {
  evaluate,
  parseWhen,
  type Lookup,
  type When,
} from "../contextkey/when";
import { parseKeys, type Chord, type Platform } from "./chord";
import { isBare, pressId, type KeyboardMapper, type Press } from "./mapper";

/** Lowest first: a later source overrides an earlier one (ARCHITECTURE 5.2). */
export const WEIGHTS = ["core", "builtin", "extension", "user"] as const;
export type Weight = (typeof WEIGHTS)[number];

/** A binding as contributions and `keybindings.json` write it. */
export interface KeybindingRule {
  /** Chords separated by spaces: `mod+k mod+s`. */
  readonly key: string;
  readonly command: string;
  readonly args?: unknown;
  readonly when?: string;
}

/** A user rule that removes defaults: `-command`, narrowed by `key` and `when`. */
export interface KeybindingRemoval {
  readonly key?: string;
  readonly command: `-${string}`;
  readonly when?: string;
}

export interface Binding {
  readonly presses: readonly [Press, ...Press[]];
  /** The rule's chords before the layout, as a native menu names them. */
  readonly chords: readonly [Chord, ...Chord[]];
  /** The presses as `pressId` gives them. */
  readonly ids: readonly string[];
  readonly command: string;
  readonly args: unknown;
  readonly when: When | undefined;
  readonly weight: Weight;
}

export type Resolution =
  | { readonly kind: "none" }
  | { readonly kind: "chord" }
  | { readonly kind: "command"; readonly binding: Binding };

export interface Source {
  readonly weight: Weight;
  readonly rules: readonly (KeybindingRule | KeybindingRemoval)[];
}

const BARE_OK = parseWhen("(listFocus || pageFocus) && !inputFocus");
const QUICK_OPEN = parseWhen("inQuickOpen");
const QUICK_OPEN_MANY = parseWhen("inQuickOpen && quickOpenCanPickMany");
/** Bare keys that edit no line of text, so they drive quick access's list from its input. */
const QUICK_OPEN_KEYS = new Set(["ArrowUp", "ArrowDown", "Enter"]);

/**
 * Resolution as in VS Code's keybindingResolver (1.144.0): rules sorted by
 * weight, removals applied, and the last rule whose `when` holds wins. If
 * that rule needs more chords, the resolver waits for them.
 */
export class Resolver {
  readonly #bindings: readonly Binding[];
  readonly #byFirst = new Map<string, Binding[]>();

  constructor(sources: readonly Source[], mapper: KeyboardMapper) {
    const ordered = [...sources].sort(
      (a, b) => WEIGHTS.indexOf(a.weight) - WEIGHTS.indexOf(b.weight),
    );
    const bindings: Binding[] = [];
    const removals: Removal[] = [];
    for (const { weight, rules } of ordered) {
      for (const rule of rules) {
        if (isRemoval(rule)) {
          const chords =
            rule.key === undefined
              ? undefined
              : pressesOf(parseKeys(rule.key, mapper.platform), mapper);
          if (rule.key !== undefined && !chords) continue;
          removals.push({
            command: rule.command.slice(1),
            ids: chords?.map(pressId),
            when: rule.when === undefined ? undefined : parseWhen(rule.when),
          });
          continue;
        }
        const chords = parseKeys(rule.key, mapper.platform);
        const presses = pressesOf(chords, mapper);
        if (!presses) continue;
        bindings.push({
          presses,
          chords,
          ids: presses.map(pressId),
          command: rule.command,
          args: rule.args,
          when: rule.when === undefined ? undefined : parseWhen(rule.when),
          weight,
        });
      }
    }
    this.#bindings = bindings.filter(
      (binding) =>
        binding.weight === "user" ||
        !removals.some((removal) => removes(removal, binding)),
    );
    for (const binding of this.#bindings) {
      const first = pressId(binding.presses[0]);
      const list = this.#byFirst.get(first) ?? [];
      list.push(binding);
      this.#byFirst.set(first, list);
    }
  }

  /**
   * `pending` holds the chords pressed so far; `holds` tells whether a
   * binding may fire, given its command's enablement.
   */
  resolve(
    pending: readonly Press[],
    press: Press,
    lookup: Lookup,
    holds: (binding: Binding) => boolean,
  ): Resolution {
    const pressed = [...pending, press].map(pressId);
    const candidates = this.#byFirst.get(pressId(pending[0] ?? press)) ?? [];
    for (const binding of [...candidates].reverse()) {
      if (binding.ids.length < pressed.length) continue;
      if (pressed.some((id, at) => id !== binding.ids[at])) continue;
      if (binding.when && !evaluate(binding.when, lookup)) continue;
      if (isBare(binding.presses[0]) && !bareFires(binding.presses[0], lookup))
        continue;
      if (!holds(binding)) continue;
      return binding.ids.length > pressed.length
        ? { kind: "chord" }
        : { kind: "command", binding };
    }
    return { kind: "none" };
  }

  /** The bindings of a command that resolve to it where their `when` holds, the one that wins first. */
  bindingsOf(command: string): Binding[] {
    return this.#bindings
      .filter(
        (binding) => binding.command === command && !this.#shadowed(binding),
      )
      .reverse();
  }

  /** Whether a later rule of another command, on the same presses or on chords that start or continue the binding's, wins wherever the binding's `when` holds; whether that command is enabled is not weighed. */
  #shadowed(binding: Binding): boolean {
    const sharing = this.#byFirst.get(pressId(binding.presses[0])) ?? [];
    return sharing
      .slice(sharing.indexOf(binding) + 1)
      .some(
        (later) =>
          later.command !== binding.command &&
          overlaps(later.ids, binding.ids) &&
          covers(binding.when, [later.when]),
      );
  }
}

function overlaps(a: readonly string[], b: readonly string[]): boolean {
  return a.slice(0, b.length).every((id, at) => id === b[at]);
}

/** Bare keys fire in a focused list or page, and ↑, ↓ and Enter in quick access too, with Space where it takes ticked rows (ARCHITECTURE 5.2). */
function bareFires(press: Press, lookup: Lookup): boolean {
  const id = pressId(press);
  return (
    evaluate(BARE_OK, lookup) ||
    (QUICK_OPEN_KEYS.has(id) && evaluate(QUICK_OPEN, lookup)) ||
    (id === "Space" && evaluate(QUICK_OPEN_MANY, lookup))
  );
}

function isRemoval(
  rule: KeybindingRule | KeybindingRemoval,
): rule is KeybindingRemoval {
  return rule.command.startsWith("-");
}

/** Undefined where the layout has no key for a character of the binding. */
function pressesOf(
  chords: readonly [Chord, ...Chord[]],
  mapper: KeyboardMapper,
): readonly [Press, ...Press[]] | undefined {
  const [first, ...rest] = chords.map((chord) => mapper.press(chord));
  const mapped = rest.filter((press) => press !== undefined);
  if (!first || mapped.length !== rest.length) return undefined;
  return [first, ...mapped];
}

/** Throws on a rule whose keys or `when` do not parse, on any layout. */
export function validate(
  rule: KeybindingRule | KeybindingRemoval,
  platform: Platform,
): void {
  if (rule.when !== undefined) parseWhen(rule.when);
  if (isRemoval(rule)) {
    if (rule.key !== undefined) parseKeys(rule.key, platform);
    return;
  }
  parseKeys(rule.key, platform);
}

/** A removal as the resolver weighs it: its keys are as many presses as it names. */
interface Removal {
  readonly command: string;
  readonly ids: readonly string[] | undefined;
  readonly when: When | undefined;
}

/**
 * A removal drops the default bindings of its command, as VS Code's does
 * (keybindingResolver.ts at 1.144.0): the removal's presses are a prefix of
 * the binding's, and the binding's `when` implies the removal's, `true` being
 * no `when`.
 */
function removes(removal: Removal, binding: Binding): boolean {
  if (removal.command !== binding.command) return false;
  if (removal.ids?.some((id, at) => id !== binding.ids[at])) return false;
  return (
    removal.when === undefined ||
    removal.when.op === "true" ||
    covers(binding.when, [removal.when])
  );
}
