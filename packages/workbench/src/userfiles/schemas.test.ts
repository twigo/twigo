import { Marked } from "monaco-editor/base/common/marked/marked";
import { Uri } from "monaco-editor/editor";
import { JSONWorker } from "monaco-editor/languages/features/json/jsonWorker";
import { jsonDefaults } from "monaco-editor/languages/features/json/register";
import { SETTINGS_SCHEMA, type UserFile } from "@twigo/protocol";
import { expect, test } from "vitest";
import { setJsonSchema } from "../monaco/json";
import { keybindingsSchema, whenSuggestions, whenWordAt } from "./schemas";

const COMMANDS = [
  { id: "a.open", title: "Open", category: "File" },
  { id: "a.close", title: "Close", category: "File", internal: true },
];

async function inWorker<T>(
  file: UserFile,
  schema: object,
  text: string,
  ask: (worker: JSONWorker, uri: string) => Promise<T>,
): Promise<T> {
  const model = Uri.from({ scheme: "twigo-edit", path: `/${file}.json` });
  const source = `twigo-schema:/${file}`;
  setJsonSchema(model, source, schema);
  const worker = new JSONWorker(
    {
      getMirrorModels: () => [{ uri: model, version: 1, getValue: () => text }],
    },
    {
      languageId: "json",
      languageSettings: jsonDefaults.diagnosticsOptions,
      enableSchemaRequest: false,
    },
  );
  try {
    return await ask(worker, model.toString());
  } finally {
    setJsonSchema(model, source, undefined);
  }
}

async function problemsOf(text: string): Promise<string[]> {
  const found = await inWorker(
    "keybindings",
    keybindingsSchema(COMMANDS),
    text,
    (worker, uri) => worker.doValidation(uri),
  );
  return found.map(({ message }) => message);
}

async function hoverOf(text: string, at: string): Promise<string | undefined> {
  const hover = await inWorker(
    "settings",
    SETTINGS_SCHEMA,
    text,
    (worker, uri) =>
      worker.doHover(uri, { line: 0, character: text.indexOf(at) + 1 }),
  );
  return hover?.contents.join("\n\n");
}

const ON_START = "What the saved forwards of a space do when Twigo starts.";

test.each([
  ["", ""],
  ['"[context:prod-*]": {', "}"],
])(
  "a hover on a value of forwards.onStart or on its key shows the key's description, and the value's after it where the value is one of them: %s",
  async (open, close) => {
    const text = (value: string) =>
      `{${open}"forwards.onStart": "${value}"${close}}`;
    expect(await hoverOf(text("paused"), '"paused"')).toBe(ON_START);
    const stopped = `${ON_START}\n\n\`stopped\`: They come back stopped.`;
    expect(await hoverOf(text("stopped"), '"stopped"')).toBe(stopped);
    expect(await hoverOf(text("stopped"), '"forwards.onStart"')).toBe(stopped);
  },
);

test("a hover on any setting's key shows its description first as Markdown, at the top and in a section, and on a section the section's", async () => {
  type Properties = Record<
    string,
    { default: unknown; markdownDescription: string }
  >;
  const schema = SETTINGS_SCHEMA as {
    properties: Properties;
    patternProperties: Record<
      string,
      { markdownDescription: string; properties: Properties }
    >;
  };
  const [section] = Object.values(schema.patternProperties);
  if (!section) throw new Error("no section");
  const places: [Properties, (entry: string) => string][] = [
    [schema.properties, (entry) => `{${entry}}`],
    [section.properties, (entry) => `{"[context:prod-*]": {${entry}}}`],
  ];
  for (const [properties, place] of places) {
    for (const [key, { default: value, markdownDescription }] of Object.entries(
      properties,
    )) {
      const hover = await hoverOf(
        place(`"${key}": ${JSON.stringify(value)}`),
        `"${key}"`,
      );
      expect(hover?.slice(0, markdownDescription.length), key).toBe(
        markdownDescription,
      );
    }
  }
  expect(await hoverOf('{"[context:prod-*]": {}}', '"[context')).toBe(
    section.markdownDescription,
  );
});

function markdownOf(value: unknown, at = ""): [string, string][] {
  if (Array.isArray(value))
    return value.flatMap((inner, index) => markdownOf(inner, `${at}/${index}`));
  if (typeof value !== "object" || value === null) return [];
  return Object.entries(value).flatMap(([key, inner]): [string, string][] => {
    if (key === "markdownDescription" && typeof inner === "string")
      return [[`${at}/${key}`, inner]];
    if (key === "markdownEnumDescriptions" && Array.isArray(inner))
      return inner.flatMap((markdown, index): [string, string][] =>
        typeof markdown === "string"
          ? [[`${at}/${key}/${index}`, markdown]]
          : [],
      );
    return markdownOf(inner, `${at}/${key}`);
  });
}

test("no description in the settings schema holds what Monaco's marked reads as raw HTML, which a hover drops", () => {
  const described = markdownOf(SETTINGS_SCHEMA);
  expect(described.length).toBeGreaterThan(0);
  const marked = new Marked();
  const html = described.flatMap(([place, markdown]) => {
    const raw: string[] = [];
    marked.walkTokens(marked.lexer(markdown), (token) => {
      if (token.type === "html") raw.push(token.raw);
    });
    return raw.map((tag) => `${place}: ${tag}`);
  });
  expect(html).toEqual([]);
});

test.each([
  [
    '[{"key": "mod+k", "comand": "x"}]',
    ["Property comand is not allowed.", 'Missing property "command".'],
  ],
  ['[{"command": "x"}]', ['Missing property "key".']],
  ["[{}]", ['Missing property "command".']],
  ["[1]", ['Incorrect type. Expected "object".']],
])(
  "a rule the core's reader refuses is marked as it is typed: %s",
  async (text, problems) => {
    expect((await problemsOf(text)).sort()).toEqual([...problems].sort());
  },
);

test.each([
  "[]",
  '// mine\n[{"key": "mod+k", "command": "a.open", "when": "editorFocus", "args": {"to": 1},},]',
  '[{"command": "-a.open"}]',
  '[{"key": "mod+k", "command": "-a.open"}]',
  '[{"key": "mod+k", "command": "registered.later"}]',
])("a rule the core's reader takes is not marked: %s", async (text) => {
  expect(await problemsOf(text)).toEqual([]);
});

test("the public commands are offered for a command, each also as the removal of its bindings, with the words the palette shows", () => {
  const schema = keybindingsSchema(COMMANDS) as {
    items: { properties: { command: { anyOf: object[] } } };
  };
  expect(schema.items.properties.command.anyOf).toEqual([
    { type: "string", enum: ["a.open"], enumDescriptions: ["File: Open"] },
    { type: "string", enum: ["-a.open"], enumDescriptions: ["File: Open"] },
    { type: "string" },
  ]);
});

test("the cursor in the value of a when is told, with the characters a context key offered there replaces", () => {
  expect(whenWordAt('  "when": "editorFocus && res')).toBe(3);
  expect(whenWordAt('  "when": "editorFocus && ')).toBe(0);
  expect(whenWordAt('"when":"!res.cap')).toBe(7);
  expect(whenWordAt('  "when": "')).toBe(0);
});

test("nothing is offered anywhere else: in a command, in a key, in the first string, after a closed string or outside one", () => {
  expect(whenWordAt('  { "key": "mod+j", "command": "')).toBeUndefined();
  expect(whenWordAt('  "whe')).toBeUndefined();
  expect(whenWordAt('  "key": "mod+')).toBeUndefined();
  expect(whenWordAt('  "when": "a.b", ')).toBeUndefined();
  expect(whenWordAt('  "when": ')).toBeUndefined();
  expect(whenWordAt('  "args": { "when": "x" }, "key": "')).toBeUndefined();
});

test("only the public context keys are offered, and no family", () => {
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
