import { expect, test } from "vitest";
import { commandSuggestions, completionAt, whenSuggestions } from "./schemas";

test("the cursor in the value of a command or a when is told, and the characters a suggestion replaces", () => {
  expect(completionAt('  { "key": "mod+j", "command": "')).toEqual({
    property: "command",
    replaces: 0,
  });
  expect(completionAt('{ "command": "k8s.res')).toEqual({
    property: "command",
    replaces: 7,
  });
  expect(completionAt('  "when": "editorFocus && res')).toEqual({
    property: "when",
    replaces: 3,
  });
  expect(completionAt('  "when": "editorFocus && ')).toEqual({
    property: "when",
    replaces: 0,
  });
  expect(completionAt('"when":"!res.cap')).toEqual({
    property: "when",
    replaces: 7,
  });
});

test("nothing is completed anywhere else: in a key, in the first string, after a closed string or outside one", () => {
  expect(completionAt('  "com')).toBeUndefined();
  expect(completionAt('  "key": "mod+')).toBeUndefined();
  expect(completionAt('  "command": "a.b", ')).toBeUndefined();
  expect(completionAt('  "command": ')).toBeUndefined();
  expect(
    completionAt('  "args": { "command": "x" }, "key": "'),
  ).toBeUndefined();
});

test("only the public commands are suggested, each also as the removal of its bindings", () => {
  expect(
    commandSuggestions([
      { id: "a.open", title: "Open", category: "File" },
      { id: "a.close", title: "Close", category: "File", internal: true },
    ]).map(({ label }) => label),
  ).toEqual(["a.open", "-a.open"]);
});

test("only the public context keys are suggested, and no family", () => {
  expect(
    whenSuggestions([
      { key: "editor.type", type: "string", description: "The editor's kind." },
      {
        key: "edit.json",
        type: "string",
        description: "Plumbing.",
        internal: true,
      },
      {
        key: "resource.capability.*",
        type: "boolean",
        description: "A family.",
      },
    ]),
  ).toEqual([{ label: "editor.type", detail: "The editor's kind." }]);
});
