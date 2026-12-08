import {
  editor,
  KeyCode,
  languages,
  MarkerSeverity,
  Uri,
} from "monaco-editor/editor";
import "monaco-editor/languages/features/json/register";
// `register` loads the mode when the first JSON model is made, after Monaco
// has fixed its services as the first editor was created, and the mode brings
// every editor contribution with it: an editor made after that fails with
// "depends on UNKNOWN service ICodeLensCache".
import "monaco-editor/languages/features/json/jsonMode";
import "monaco-editor/features/clipboard/register";
import "monaco-editor/features/codeAction/register";
import "monaco-editor/features/comment/register";
import "monaco-editor/features/contextmenu/register";
import "monaco-editor/features/diffEditor/register";
import "monaco-editor/features/find/register";
import "monaco-editor/features/folding/register";
import "monaco-editor/features/gotoError/register";
import "monaco-editor/features/hover/register";
import "monaco-editor/features/linesOperations/register";
import "monaco-editor/features/multicursor/register";
import "monaco-editor/features/readOnlyMessage/register";
import "monaco-editor/features/suggest/register";
// @todo: drop this import once `features/suggest/register` imports it: 0.58's
// registers only the inline completions, so `editor.action.triggerSuggest`
// and the suggest widget do not exist without the controller.
import "monaco-editor/editor/contrib/suggest/browser/suggestController";
import "monaco-editor/features/wordOperations/register";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/languages/features/json/json.worker?worker";
import { followTheme } from "./theme";
import { setJsonSchema } from "./json";

/** Monaco asks for a language's worker by its label; the editor's own has the label of none. */
self.MonacoEnvironment = {
  getWorker: (_id, label) =>
    label === "json" ? new JsonWorker() : new EditorWorker(),
};

export { editor, KeyCode, languages, MarkerSeverity, setJsonSchema, Uri };

const FONT_SIZE = 13;

/**
 * What every editor takes: its text drawn in the app's monospace at 13 / 20,
 * no ligatures, and none of what the contributions the JSON mode loads switch
 * on in every editor (sticky scroll, links, Unicode highlights, the prompt
 * for unusual line terminators), which the YAML and diff editors never had.
 * Monaco measures the face when an editor is created and keeps the widths, so
 * an editor made before the face has loaded would put its cursor on the
 * fallback's grid; `remeasureFonts` is Monaco's way to measure again, and it
 * comes once the regular and the bold face (which it measures too) have
 * loaded or failed.
 */
export function textOptions(): editor.IEditorOptions {
  const fontFamily = getComputedStyle(document.documentElement)
    .getPropertyValue("--font-mono")
    .trim();
  const faces = [
    `${String(FONT_SIZE)}px ${fontFamily}`,
    `bold ${String(FONT_SIZE)}px ${fontFamily}`,
  ];
  if (!faces.every((face) => document.fonts.check(face))) {
    void Promise.allSettled(
      faces.map((face) => document.fonts.load(face)),
    ).then(() => {
      editor.remeasureFonts();
    });
  }
  return {
    fontFamily,
    fontSize: FONT_SIZE,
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
  };
}

followTheme();
