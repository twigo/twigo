import type { CommandDescriptor } from "../commands/registry";
import type { ContextKeyDescriptor } from "../contextkey/registry";

/**
 * The JSON Schema `keybindings.json` is checked against while it is edited:
 * the shape of a rule, as the settings file's is, with the words that tell
 * what each part means. Whether a command exists, and whether a key and a
 * `when` read, is the keybinding service's to say, and what it says reaches
 * the editor as markers.
 */
export const KEYBINDINGS_SCHEMA = {
  type: "array",
  description:
    "The rules that bind keys to commands over Twigo's own, in the order they are written: the last rule that matches wins.",
  items: {
    type: "object",
    properties: {
      key: {
        type: "string",
        description:
          "The chords of the key, separated by spaces: `mod+k mod+s`. `mod` is ⌘ on macOS and Ctrl elsewhere.",
      },
      command: {
        type: "string",
        description:
          "The command the key runs. A command with a leading `-` removes the bindings of that command, those of `key` alone when it is given.",
      },
      when: {
        type: "string",
        description: "The context in which the rule holds, as an expression.",
      },
      args: { description: "What the command is given." },
    },
  },
} as const;

/** What an editor completes inside the string of a rule's `command` or `when`. */
export interface Completion {
  readonly property: "command" | "when";
  /** How many characters before the cursor the suggestion replaces. */
  readonly replaces: number;
}

const STRING_OF = /"(command|when)"\s*:\s*"([^"\\]*)$/;
const WORD = /[A-Za-z0-9_.]*$/;

/**
 * Where in a line of `keybindings.json` the cursor is in the value of a
 * `command` or a `when`, which `before`, the line up to it, tells: the
 * string cannot continue over a line.
 */
export function completionAt(before: string): Completion | undefined {
  const found = STRING_OF.exec(before);
  const [, property, typed = ""] = found ?? [];
  if (property === "command") return { property, replaces: typed.length };
  if (property === "when") {
    return { property, replaces: WORD.exec(typed)?.[0].length ?? 0 };
  }
  return undefined;
}

export interface Suggestion {
  readonly label: string;
  readonly detail: string;
}

/** The commands a person's rule may name: the public ones, and each as the removal of its bindings. */
export function commandSuggestions(
  commands: readonly CommandDescriptor[],
): readonly Suggestion[] {
  return commands
    .filter(({ internal }) => internal !== true)
    .flatMap(({ id, title }) => [
      { label: id, detail: title },
      { label: `-${id}`, detail: `Removes the bindings of ${title}` },
    ]);
}

/** The context keys a `when` may name: the public ones, with no family, which has no key of its own. */
export function whenSuggestions(
  keys: readonly ContextKeyDescriptor[],
): readonly Suggestion[] {
  return keys
    .filter(({ internal, key }) => internal !== true && !key.endsWith("*"))
    .map(({ key, description }) => ({ label: key, detail: description }));
}
