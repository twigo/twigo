import type { CommandDescriptor } from "../commands/registry";
import type { ContextKeyDescriptor } from "../contextkey/registry";

/**
 * The JSON Schema `keybindings.json` is checked against while it is edited,
 * built from the commands as VS Code 1.144.0 builds its own: a rule takes
 * only a key, a command, a when and args, needs a command, and a key unless
 * its command starts with `-`, as the core's reader holds. The public
 * commands, and each as the removal of its bindings, are the values it
 * offers for `command`, while any string passes, since a command may be
 * registered after the rule is written. Whether a command exists, and whether
 * a key and a `when` read, is the keybinding service's to say, and what it
 * says reaches the editor as markers.
 */
export function keybindingsSchema(
  commands: readonly CommandDescriptor[],
): object {
  const offered = commands.filter(({ internal }) => internal !== true);
  const ids = offered.map(({ id }) => id);
  const titles = offered.map(({ category, title }) => `${category}: ${title}`);
  return {
    type: "array",
    description:
      "The rules that bind keys to commands over Twigo's own, in the order they are written: the last rule that matches wins.",
    items: {
      type: "object",
      required: ["command"],
      if: {
        required: ["command"],
        properties: { command: { type: "string", not: { pattern: "^-" } } },
      },
      then: { required: ["key"] },
      additionalProperties: false,
      properties: {
        key: {
          type: "string",
          description:
            "The chords of the key, separated by spaces: `mod+k mod+s`. `mod` is ⌘ on macOS and Ctrl elsewhere.",
        },
        command: {
          description:
            "The command the key runs. A command with a leading `-` removes the bindings of that command, those of `key` alone when it is given.",
          anyOf: [
            { type: "string", enum: ids, enumDescriptions: titles },
            {
              type: "string",
              enum: ids.map((id) => `-${id}`),
              enumDescriptions: titles,
            },
            { type: "string" },
          ],
        },
        when: {
          type: "string",
          description: "The context in which the rule holds, as an expression.",
        },
        args: { description: "What the command is given." },
      },
    },
  };
}

const WHEN = /"when"\s*:\s*"([^"\\]*)$/;
const WORD = /[A-Za-z0-9_.]*$/;

/**
 * How many characters before the cursor a context key offered there
 * replaces, where the cursor is in the value of a `when`, which `before`, the
 * line up to it, tells: the string cannot continue over a line.
 */
export function whenWordAt(before: string): number | undefined {
  const typed = WHEN.exec(before)?.[1];
  return typed === undefined ? undefined : (WORD.exec(typed)?.[0].length ?? 0);
}

export interface Suggestion {
  readonly label: string;
  readonly detail: string;
}

/** The context keys a `when` may name: the public ones, with no family, which has no key of its own. */
export function whenSuggestions(
  keys: readonly ContextKeyDescriptor[],
): readonly Suggestion[] {
  return keys
    .filter(({ internal, key }) => internal !== true && !key.endsWith("*"))
    .map(({ key, description }) => ({ label: key, detail: description }));
}
