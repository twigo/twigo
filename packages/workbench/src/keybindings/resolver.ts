import { covers } from "../contextkey/implication";
import { whenIsEntirelyIncluded } from "../contextkey/included";
import {
  evaluate,
  parseWhen,
  type Lookup,
  type When,
} from "../contextkey/when";
import type { Chord } from "./chord";
import { isBare, pressId, type KeyboardMapper, type Press } from "./mapper";
import type { Removal, Rule } from "./rules";

/** Lowest first: a later source overrides an earlier one (ARCHITECTURE 5.2). */
export const WEIGHTS = ["core", "builtin", "extension", "user"] as const;
export type Weight = (typeof WEIGHTS)[number];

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
  readonly rules: readonly Rule[];
  readonly removals: readonly Removal[];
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
  readonly #byCommand = new Map<string, readonly Binding[]>();

  /** The rules and removals whose keys the layout has no key for. */
  readonly unmapped: readonly (Rule | Removal)[];

  constructor(sources: readonly Source[], mapper: KeyboardMapper) {
    const ordered = [...sources].sort(
      (a, b) => WEIGHTS.indexOf(a.weight) - WEIGHTS.indexOf(b.weight),
    );
    const bindings: Binding[] = [];
    const removals: Resolved[] = [];
    const unmapped: (Rule | Removal)[] = [];
    for (const { weight, rules, removals: written } of ordered) {
      for (const rule of rules) {
        const presses = pressesOf(rule.chords, mapper);
        if (!presses) {
          unmapped.push(rule);
          continue;
        }
        const { command, args, chords, when } = rule;
        bindings.push({
          presses,
          chords,
          ids: presses.map(pressId),
          command,
          args,
          when,
          weight,
        });
      }
      for (const removal of written) {
        const { command, chords, when } = removal;
        const presses = chords && pressesOf(chords, mapper);
        if (chords && !presses) {
          unmapped.push(removal);
          continue;
        }
        removals.push({ command, ids: presses?.map(pressId), when });
      }
    }
    this.unmapped = unmapped;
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
  bindingsOf(command: string): readonly Binding[] {
    const known = this.#byCommand.get(command);
    if (known) return known;
    const bindings = this.#bindings
      .filter(
        (binding) => binding.command === command && !this.#shadowed(binding),
      )
      .reverse();
    this.#byCommand.set(command, bindings);
    return bindings;
  }

  /**
   * Whether later rules of other commands, on the same presses or on chords
   * that start or continue the binding's, win wherever the binding's `when`
   * holds. A rule alone takes the key where the binding's `when` implies its
   * own, as VS Code's `_addKeyPress` weighs each, structural and of any size;
   * rules take it together where their `when`s cover the binding's, which the
   * truth table shows only up to its limit, and past it the binding stays.
   * Whether those commands are enabled is not weighed.
   */
  #shadowed(binding: Binding): boolean {
    const sharing = this.#byFirst.get(pressId(binding.presses[0])) ?? [];
    const taking = sharing
      .slice(sharing.indexOf(binding) + 1)
      .filter(
        (later) =>
          later.command !== binding.command && overlaps(later.ids, binding.ids),
      );
    const whens = taking.map(({ when }) => when);
    return (
      whens.length > 0 &&
      (whens.some((when) => whenIsEntirelyIncluded(binding.when, when)) ||
        covers(binding.when, whens))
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

/** A removal on the layout: the presses it names, if it names any. */
interface Resolved {
  readonly command: string;
  readonly ids: readonly string[] | undefined;
  readonly when: When | undefined;
}

/**
 * A removal drops the default bindings of its command, as VS Code's
 * `handleRemovals` does (keybindingResolver.ts at 1.144.0): the removal's
 * presses are a prefix of the binding's, and the binding's `when` implies the
 * removal's, `true` being no `when`.
 */
function removes(removal: Resolved, binding: Binding): boolean {
  if (removal.command !== binding.command) return false;
  if (removal.ids?.some((id, at) => id !== binding.ids[at])) return false;
  return whenIsEntirelyIncluded(binding.when, removal.when);
}
