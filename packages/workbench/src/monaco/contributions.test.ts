import { EditorExtensionsRegistry } from "monaco-editor/editor/browser/editorExtensions";
import { expect, test, vi } from "vitest";

vi.mock("monaco-editor/editor/editor.worker?worker", () => ({
  default: vi.fn(),
}));
vi.mock("monaco-editor/languages/features/json/json.worker?worker", () => ({
  default: vi.fn(),
}));
vi.mock("./theme", () => ({ followTheme: () => undefined }));

const registered = () => [
  ...EditorExtensionsRegistry.getEditorContributions().map(({ id }) => id),
  ...EditorExtensionsRegistry.getEditorActions().map(({ id }) => id),
];

test("the JSON mode, which the first JSON model loads, gives the editors no contribution or action of its own", async () => {
  await import(".");
  const before = registered();
  expect(before).toContain("editor.contrib.suggestController");

  await import("monaco-editor/languages/features/json/jsonMode");

  expect(registered()).toEqual(before);
});
