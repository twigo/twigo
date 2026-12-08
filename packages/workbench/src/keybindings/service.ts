import type { KeyboardLayout } from "@twigo/protocol";
import { Changes } from "../changes";
import type { Commands } from "../commands/registry";
import type { ContextKeys } from "../contextkey/service";
import type { Chord, Platform } from "./chord";
import { KeyboardMapper, type Press } from "./mapper";
import type { KeybindingProblem } from "./problems";
import {
  Resolver,
  type Binding,
  type Resolution,
  type Weight,
} from "./resolver";
import {
  readRules,
  type KeybindingRemoval,
  type KeybindingRule,
  type Read,
  type Removal,
  type Rule,
} from "./rules";

/** A binding's keys for a control: `⇧⌘P` as the keycap prints them, `Shift+Meta+P` for `aria-keyshortcuts`, which has none for a chord of several presses. */
export interface Keys {
  readonly label: string;
  readonly shortcut: string | undefined;
}

/** Rules that someone other than Twigo wrote: a person's or an extension's. Where `strict`, one of ours that cannot be taken is a programming error, and theirs is left out and reported. */
const foreign = (weight: Weight): boolean =>
  weight === "user" || weight === "extension";

/** A list of rules that came from one place, which replaces or withdraws them as a whole. */
export interface KeybindingSource {
  readonly weight: Weight;
  dispose(): void;
}

/**
 * Dispatches key presses to commands (ARCHITECTURE 5.2). Rules come in by
 * source; the resolver is rebuilt when a source or the layout changes. A rule
 * that cannot be taken is left out and reported, and the rest apply.
 */
export class Keybindings {
  readonly #sources = new Map<KeybindingSource, Read>();
  readonly changes = new Changes();
  /** Moves when what `problems` answers may have: a source, the layout or, for a rule someone else wrote, the commands changed. */
  readonly problemsChanged = new Changes();
  #mapper: KeyboardMapper;
  #resolver: Resolver | undefined;
  #pending: readonly Press[] = [];

  constructor(
    private readonly commands: Commands,
    private readonly keys: ContextKeys,
    layout: KeyboardLayout,
    platform: Platform,
  ) {
    this.#mapper = new KeyboardMapper(layout, platform);
    const recheck = () => {
      if (this.#hasForeignRules()) this.#changed();
    };
    commands.changes.subscribe(recheck);
    keys.registry.changes.subscribe(recheck);
  }

  register(
    weight: Weight,
    rules: readonly (KeybindingRule | KeybindingRemoval)[],
  ): KeybindingSource {
    const source: KeybindingSource = {
      weight,
      dispose: () => {
        if (this.#sources.delete(source)) this.#changed();
      },
    };
    this.#sources.set(source, this.#read(weight, rules));
    this.#changed();
    return source;
  }

  /** Swaps the rules of a source for these, in one change. */
  replace(
    source: KeybindingSource,
    rules: readonly (KeybindingRule | KeybindingRemoval)[],
  ): void {
    if (!this.#sources.has(source)) throw new Error("the source is disposed");
    this.#sources.set(source, this.#read(source.weight, rules));
    this.#changed();
  }

  /** The rules and removals of the sources of a weight, as they parsed. */
  rules(weight: Weight): readonly (Rule | Removal)[] {
    return [...this.#sources]
      .filter(([source]) => source.weight === weight)
      .flatMap(([, { rules, removals }]) => [...rules, ...removals]);
  }

  /** What was wrong with the source's rules, each with the place its writer gave it: a written rule that does not parse, a key the layout cannot type and, for a rule someone else wrote, a command that does not exist or a context key nobody registered. */
  problems(source: KeybindingSource): readonly KeybindingProblem[] {
    const read = this.#sources.get(source);
    if (!read) return [];
    const taken = [...read.rules, ...read.removals];
    const userTaken = foreign(source.weight) ? taken : [];
    const { unmapped } = this.#resolve();
    return [
      ...read.problems,
      ...taken
        .filter((rule) => unmapped.includes(rule))
        .map(({ place }): KeybindingProblem => ({
          place,
          code: "keybindings.key-unmapped",
          message: "The keyboard layout has no key that types this key.",
        })),
      ...userTaken
        .filter(({ command }) => !this.commands.get(command))
        .map(({ place }): KeybindingProblem => ({
          place,
          code: "keybindings.unknown-command",
          message: "Twigo has no command by this name.",
        })),
      ...userTaken
        .filter((rule) => this.#readsUnknownKey(rule))
        .map(({ place }): KeybindingProblem => ({
          place,
          code: "keybindings.unknown-context-key",
          message:
            "The when expression reads a context key Twigo does not have.",
        })),
    ];
  }

  setLayout(layout: KeyboardLayout): void {
    this.#mapper = new KeyboardMapper(layout, this.#mapper.platform);
    this.#changed();
  }

  /** The chords pressed so far while a chord waits for its next key. */
  get pending(): readonly Press[] {
    return this.#pending;
  }

  /** Handles a keydown; true when the event was a binding's and is consumed. */
  dispatch(event: KeyboardEvent): boolean {
    if (event.defaultPrevented || event.isComposing) return false;
    const found = this.#resolution(event);
    if (!found) return false;
    const { press, lookup, resolution } = found;
    const waited = this.#pending.length > 0;
    if (resolution.kind === "none") {
      if (!waited) return false;
      this.#setPending([]);
      event.preventDefault();
      return true;
    }
    event.preventDefault();
    if (resolution.kind === "chord") {
      this.#setPending([...this.#pending, press]);
      return true;
    }
    this.#setPending([]);
    const { command, args } = resolution.binding;
    void this.commands.execute(command, lookup, args);
    return true;
  }

  /**
   * What a keydown would do, where it happens, and nothing runs: a terminal
   * asks it to decide which keys it keeps. `waiting` holds while a chord
   * waits for its next key, which then breaks or finishes the chord, bound or
   * not. None for a key that is no press, such as a modifier alone.
   */
  softDispatch(
    event: KeyboardEvent,
  ): { resolution: Resolution; waiting: boolean } | undefined {
    const found = this.#resolution(event);
    return (
      found && {
        resolution: found.resolution,
        waiting: this.#pending.length > 0,
      }
    );
  }

  /** The binding that wins for a command, if any. */
  primary(command: string): Binding | undefined {
    return this.#resolve().bindingsOf(command)[0];
  }

  label(presses: readonly Press[]): string {
    return presses.map((press) => this.#mapper.label(press)).join(" ");
  }

  /** What a control shows of a command's binding: its keys as the platform writes them, and as `aria-keyshortcuts` says them, which cannot say a chord of several presses. */
  keysOf(command: string): Keys | undefined {
    const binding = this.primary(command);
    if (!binding) return undefined;
    const [press, ...rest] = binding.presses;
    return {
      label: this.label(binding.presses),
      shortcut: rest.length === 0 ? this.#mapper.shortcut(press) : undefined,
    };
  }

  /** The chord as the macOS menu names it (`Cmd+B`), where the OS can take it for a menu item. */
  accelerator(chord: Chord): string | undefined {
    return this.#mapper.accelerator(chord);
  }

  #resolution(event: KeyboardEvent) {
    const press = this.#mapper.fromEvent(event);
    if (!press) return undefined;
    const target = event.target instanceof Element ? event.target : null;
    const lookup = this.keys.lookup(target);
    const resolution = this.#resolve().resolve(
      this.#pending,
      press,
      lookup,
      (binding) => this.commands.enabled(binding.command, lookup),
    );
    return { press, lookup, resolution };
  }

  #resolve(): Resolver {
    this.#resolver ??= new Resolver(
      [...this.#sources].map(([{ weight }, { rules, removals }]) => ({
        weight,
        rules: foreign(weight) ? rules.filter(this.#isKnown) : rules,
        removals: foreign(weight) ? removals.filter(this.#isKnown) : removals,
      })),
      this.#mapper,
    );
    return this.#resolver;
  }

  #read(
    weight: Weight,
    rules: readonly (KeybindingRule | KeybindingRemoval)[],
  ): Read {
    const read = readRules(rules, this.#mapper.platform);
    if (
      this.keys.registry.strict &&
      !foreign(weight) &&
      read.problems.length > 0
    ) {
      throw new Error(
        `a ${weight} keybinding cannot be taken: ${read.problems.map(({ code }) => code).join(", ")}`,
      );
    }
    return read;
  }

  #readsUnknownKey({ keys }: Rule | Removal): boolean {
    return keys.some((key) => !this.keys.registry.get(key));
  }

  readonly #isKnown = (rule: Rule | Removal): boolean =>
    this.commands.get(rule.command) !== undefined &&
    !this.#readsUnknownKey(rule);

  #hasForeignRules(): boolean {
    return [...this.#sources].some(
      ([{ weight }, { rules, removals }]) =>
        foreign(weight) && rules.length + removals.length > 0,
    );
  }

  #setPending(pending: readonly Press[]) {
    this.#pending = pending;
    this.changes.emit();
  }

  #changed() {
    this.#resolver = undefined;
    this.#pending = [];
    this.changes.emit();
    this.problemsChanged.emit();
  }
}
