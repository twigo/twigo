/** Monaco's registry of what each editor gets, which ships no types: what its tests read. */
declare module "monaco-editor/editor/browser/editorExtensions" {
  interface Registered {
    readonly id: string;
  }

  export const EditorExtensionsRegistry: {
    getEditorContributions(): readonly Registered[];
    getEditorActions(): readonly Registered[];
  };
}

/** The JSON mode that `register` loads with the first JSON model, which ships no types. */
declare module "monaco-editor/languages/features/json/jsonMode";
