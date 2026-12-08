import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Uri } from "monaco-editor/editor";
import { setJsonSchema, textOptions } from ".";

const fake = vi.hoisted(() => ({
  remeasured: 0,
  jsonMode: 0,
  diagnostics: vi.fn<(options: unknown) => void>(),
}));

vi.mock("monaco-editor/editor", () => ({
  editor: {
    remeasureFonts: () => {
      fake.remeasured++;
    },
  },
  KeyCode: {},
  languages: {},
  MarkerSeverity: {},
  Uri: {},
}));
vi.mock("monaco-editor/features/clipboard/register", () => ({}));
vi.mock("monaco-editor/features/codeAction/register", () => ({}));
vi.mock("monaco-editor/features/comment/register", () => ({}));
vi.mock("monaco-editor/features/contextmenu/register", () => ({}));
vi.mock("monaco-editor/features/diffEditor/register", () => ({}));
vi.mock("monaco-editor/features/find/register", () => ({}));
vi.mock("monaco-editor/features/folding/register", () => ({}));
vi.mock("monaco-editor/features/gotoError/register", () => ({}));
vi.mock("monaco-editor/features/hover/register", () => ({}));
vi.mock("monaco-editor/features/linesOperations/register", () => ({}));
vi.mock("monaco-editor/features/multicursor/register", () => ({}));
vi.mock("monaco-editor/features/readOnlyMessage/register", () => ({}));
vi.mock("monaco-editor/features/suggest/register", () => ({}));
vi.mock(
  "monaco-editor/editor/contrib/suggest/browser/suggestController",
  () => ({}),
);
vi.mock("monaco-editor/features/wordOperations/register", () => ({}));
vi.mock("monaco-editor/editor/editor.worker?worker", () => ({
  default: function EditorWorker() {
    return { made: "the editor's" };
  },
}));
vi.mock("monaco-editor/languages/features/json/json.worker?worker", () => ({
  default: function JsonWorker() {
    return { made: "json's" };
  },
}));
vi.mock("monaco-editor/languages/features/json/jsonMode", () => {
  fake.jsonMode++;
  return {};
});
vi.mock("monaco-editor/languages/features/json/register", () => ({
  jsonDefaults: { setDiagnosticsOptions: fake.diagnostics },
}));
vi.mock("./theme", () => ({ followTheme: () => undefined }));

const FAMILY = '"JetBrains Mono", monospace';
const REGULAR = `13px ${FAMILY}`;
const BOLD = `bold 13px ${FAMILY}`;

const loaded = new Set<string>();
const loading = new Map<string, (loaded: boolean) => void>();

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
  document.documentElement.style.setProperty("--font-mono", FAMILY);
  Object.defineProperty(document, "fonts", {
    configurable: true,
    value: {
      check: (face: string) => loaded.has(face),
      load: (face: string) =>
        new Promise((resolve, reject) => {
          loading.set(face, (ok) => {
            if (ok) resolve([]);
            else reject(new Error("the face did not load"));
          });
        }),
    },
  });
});

afterEach(() => {
  Reflect.deleteProperty(document, "fonts");
  document.documentElement.style.removeProperty("--font-mono");
  loaded.clear();
  loading.clear();
  fake.remeasured = 0;
});

test("the text is the app's monospace at 13 / 20 without ligatures, and an editor made with both faces loaded measures nothing again", async () => {
  loaded.add(REGULAR).add(BOLD);

  expect(textOptions()).toEqual({
    fontFamily: FAMILY,
    fontSize: 13,
    lineHeight: 20,
    fontLigatures: false,
    stickyScroll: { enabled: false },
    links: false,
    unicodeHighlight: {
      ambiguousCharacters: false,
      invisibleCharacters: false,
      nonBasicASCII: false,
    },
    unusualLineTerminators: "off",
  });

  await settled();
  expect([...loading.keys()]).toEqual([]);
  expect(fake.remeasured).toBe(0);
});

test("Monaco measures again once the regular and the bold face have loaded", async () => {
  textOptions();
  expect([...loading.keys()]).toEqual([REGULAR, BOLD]);

  loading.get(REGULAR)?.(true);
  await settled();
  expect(fake.remeasured).toBe(0);

  loading.get(BOLD)?.(true);
  await vi.waitFor(() => {
    expect(fake.remeasured).toBe(1);
  });
});

test("Monaco measures again when a face fails to load, once the other has settled", async () => {
  textOptions();

  loading.get(REGULAR)?.(false);
  await settled();
  expect(fake.remeasured).toBe(0);

  loading.get(BOLD)?.(true);
  await vi.waitFor(() => {
    expect(fake.remeasured).toBe(1);
  });
});

test("Monaco's worker for the json label is the JSON language's, and any other label gets the editor's", async () => {
  const made = async (label: string) =>
    (await self.MonacoEnvironment?.getWorker?.("workerMain.js", label)) as
      { made: string } | undefined;
  expect(await made("json")).toEqual({ made: "json's" });
  expect(await made("monaco-editor-worker")).toEqual({ made: "the editor's" });
});

test("the JSON language reads comments and trailing commas as the files hold them, and validates a model by the schema it was given", () => {
  const model = (path: string) =>
    ({ toString: () => `twigo-edit:/${path}` }) as unknown as Uri;
  const settings = { type: "object" };
  const keybindings = { type: "array" };
  setJsonSchema(model("settings"), "twigo-schema:/settings", settings);
  setJsonSchema(model("keybindings"), "twigo-schema:/keybindings", keybindings);
  expect(fake.diagnostics).toHaveBeenLastCalledWith({
    validate: true,
    allowComments: true,
    comments: "ignore",
    trailingCommas: "ignore",
    schemas: [
      {
        uri: "twigo-schema:/settings",
        fileMatch: ["twigo-edit:/settings"],
        schema: settings,
      },
      {
        uri: "twigo-schema:/keybindings",
        fileMatch: ["twigo-edit:/keybindings"],
        schema: keybindings,
      },
    ],
  });

  setJsonSchema(model("settings"), "twigo-schema:/settings", undefined);
  expect(fake.diagnostics).toHaveBeenLastCalledWith(
    expect.objectContaining({
      schemas: [expect.objectContaining({ uri: "twigo-schema:/keybindings" })],
    }),
  );
});

test("the JSON mode loads with Monaco, before any editor is made, not on the first JSON model", () => {
  expect(fake.jsonMode).toBe(1);
});
