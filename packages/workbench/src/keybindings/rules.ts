import { WhenTooLarge } from "../contextkey/form";
import {
  parseWhenKeys,
  WhenSyntaxError,
  type Parsed,
  type When,
} from "../contextkey/when";
import { KeySyntaxError, parseKeys, type Chord, type Platform } from "./chord";
import type { KeybindingProblem } from "./problems";

/** A binding as contributions and `keybindings.json` write it. */
export interface KeybindingRule {
  /** Chords separated by spaces: `mod+k mod+s`. */
  readonly key: string;
  readonly command: string;
  readonly args?: unknown;
  readonly when?: string;
  /** Where its writer wrote it, which a problem with the rule names; opaque to the service. */
  readonly place?: unknown;
}

/** A rule that removes defaults: `-command`, narrowed by `key` and `when`. */
export interface KeybindingRemoval {
  readonly key?: string;
  readonly command: `-${string}`;
  readonly when?: string;
  readonly place?: unknown;
}

/** A rule whose key and `when` parse. */
export interface Rule {
  readonly place: unknown;
  readonly command: string;
  readonly args: unknown;
  readonly chords: readonly [Chord, ...Chord[]];
  readonly when: When | undefined;
  /** The context keys its `when` names as written, which the form of `a || !a` does not keep. */
  readonly keys: readonly string[];
}

/** A removal whose key and `when` parse, of the command without its `-`. */
export interface Removal {
  readonly place: unknown;
  readonly command: string;
  readonly chords: readonly [Chord, ...Chord[]] | undefined;
  readonly when: When | undefined;
  readonly keys: readonly string[];
}

/** The rules and removals of a list of written rules that parse, and a problem for each that does not. */
export interface Read {
  readonly rules: readonly Rule[];
  readonly removals: readonly Removal[];
  readonly problems: readonly KeybindingProblem[];
}

export function readRules(
  written: readonly (KeybindingRule | KeybindingRemoval)[],
  platform: Platform,
): Read {
  const rules: Rule[] = [];
  const removals: Removal[] = [];
  const problems: KeybindingProblem[] = [];
  for (const item of written) {
    const { place } = item;
    const parsed =
      item.when === undefined ? undefined : readWhen(item.when, place);
    const chords =
      item.key === undefined ? undefined : readKeys(item.key, platform, place);
    if (isProblem(chords) || isProblem(parsed)) {
      problems.push(...[chords, parsed].filter(isProblem));
    } else if (isRemoval(item)) {
      const command = item.command.slice(1);
      removals.push({
        place,
        command,
        chords,
        when: parsed?.when,
        keys: parsed?.keys ?? [],
      });
    } else if (chords) {
      const { command, args } = item;
      rules.push({
        place,
        command,
        args,
        chords,
        when: parsed?.when,
        keys: parsed?.keys ?? [],
      });
    }
  }
  return { rules, removals, problems };
}

export function isRemoval<T extends { readonly command: string }>(
  rule: T,
): rule is T & { readonly command: `-${string}` } {
  return rule.command.startsWith("-");
}

function isProblem(read: unknown): read is KeybindingProblem {
  return typeof read === "object" && read !== null && "code" in read;
}

function readKeys(
  key: string,
  platform: Platform,
  place: unknown,
): readonly [Chord, ...Chord[]] | KeybindingProblem {
  try {
    return parseKeys(key, platform);
  } catch (error) {
    if (!(error instanceof KeySyntaxError)) throw error;
    return {
      place,
      code: "keybindings.key-invalid",
      message:
        error.kind === "no-key"
          ? "The key names no key after its modifiers."
          : "The key is not a character, a key name or a physical key such as [Backquote].",
    };
  }
}

function readWhen(source: string, place: unknown): Parsed | KeybindingProblem {
  try {
    return parseWhenKeys(source);
  } catch (error) {
    if (error instanceof WhenTooLarge) {
      return {
        place,
        code: "keybindings.when-invalid",
        message:
          "The when expression is too large: building its form takes more work than Twigo allows.",
      };
    }
    if (!(error instanceof WhenSyntaxError)) throw error;
    return {
      place,
      code: "keybindings.when-invalid",
      message: `The when expression does not parse: ${error.reason} at ${String(error.offset)}.`,
    };
  }
}
