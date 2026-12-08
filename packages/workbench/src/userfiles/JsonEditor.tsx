import { useEffect, useRef } from "react";
import type { UserFile } from "@twigo/protocol";
import type { LocatedProblem } from "../keybindings/user";
import {
  editor,
  languages,
  MarkerSeverity,
  setJsonSchema,
  textOptions,
  Uri,
} from "../monaco";
import { useEditorShown, useWorkbench } from "../react";
import {
  commandSuggestions,
  completionAt,
  whenSuggestions,
  type Suggestion,
} from "./schemas";
import type { EditorBuffer } from "./service";

const MARKER_OWNER = "twigo";

export interface JsonEditorProps {
  readonly file: UserFile;
  readonly text: string;
  /** What is wrong in `text`, at its places: none for a text that is not the version they were found in. */
  readonly problems: readonly LocatedProblem[];
}

/**
 * The editor of a settings file, in Monaco's JSON language, bundled locally
 * and loaded on its first use (ARCHITECTURE 4.6). Its text lives in the
 * service of the files and its model in the service's buffer, so this keeps
 * nothing of its own. Only an editor on screen has a Monaco view, as the
 * YAML editor's.
 */
export default function JsonEditor(props: JsonEditorProps) {
  return useEditorShown() ? <ShownJsonEditor {...props} /> : null;
}

function ShownJsonEditor({ file, text, problems }: JsonEditorProps) {
  const workbench = useWorkbench();
  const { userFiles } = workbench;
  const host = useRef<HTMLDivElement>(null);
  const model = useRef<editor.ITextModel>(undefined);
  const view = useRef<editor.IStandaloneCodeEditor>(undefined);
  const latest = useRef(text);
  useEffect(() => {
    latest.current = text;
  });

  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const buffer = userFiles.buffer(file, (): EditorBuffer => ({
      model: editor.createModel(
        latest.current,
        "json",
        Uri.from({ scheme: "twigo-edit", path: `/${file}.json` }),
      ),
      view: null,
    }));
    const created = buffer.model;
    const instance = editor.create(element, {
      model: created,
      automaticLayout: true,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      ...textOptions(),
      lineNumbersMinChars: 3,
      renderLineHighlight: "none",
      tabSize: 2,
      insertSpaces: true,
      detectIndentation: false,
      quickSuggestions: { strings: true, comments: false, other: true },
      wordBasedSuggestions: "off",
    });
    if (buffer.view) instance.restoreViewState(buffer.view);
    model.current = created;
    view.current = instance;
    buffer.focus = () => {
      instance.focus();
      // In WebKit a panel that moved leaves Monaco sure it has the focus, and
      // `focus` then only corrects that belief.
      if (!element.contains(element.ownerDocument.activeElement)) {
        instance.focus();
      }
    };
    if (userFiles.takeFocus(file)) instance.focus();
    const content = created.onDidChangeContent(() => {
      userFiles.edit(file, created.getValue());
    });
    return () => {
      const held = element.contains(element.ownerDocument.activeElement);
      buffer.view = instance.saveViewState();
      buffer.focus = undefined;
      content.dispose();
      instance.dispose();
      if (held) userFiles.focus(file);
      model.current = undefined;
      view.current = undefined;
    };
  }, [file, userFiles]);

  useEffect(() => {
    const current = model.current;
    if (!current || current.getValue() === text) return;
    // `setValue` puts the cursor back at the start.
    const where = view.current?.saveViewState();
    current.setValue(text);
    if (where) view.current?.restoreViewState(where);
  }, [text]);

  useEffect(() => {
    const current = model.current;
    if (!current) return;
    let stale = false;
    const source = `twigo-schema:/${file}`;
    userFiles
      .schema(file)
      .then((schema) => {
        if (!stale) setJsonSchema(current.uri, source, schema);
      })
      .catch((error: unknown) => {
        workbench.report(error);
      });
    return () => {
      stale = true;
      setJsonSchema(current.uri, source, undefined);
    };
  }, [file, userFiles, workbench]);

  useEffect(() => {
    const current = model.current;
    if (!current) return;
    editor.setModelMarkers(
      current,
      MARKER_OWNER,
      problems.map(({ span, message }) => {
        const start = current.getPositionAt(span.start);
        const end = current.getPositionAt(span.end);
        return {
          severity: MarkerSeverity.Error,
          message,
          startLineNumber: start.lineNumber,
          startColumn: start.column,
          endLineNumber: end.lineNumber,
          endColumn: end.column,
        };
      }),
    );
  }, [file, text, problems]);

  useEffect(() => {
    const current = model.current;
    if (!current || file !== "keybindings") return;
    const kinds = languages.CompletionItemKind;
    const provider = languages.registerCompletionItemProvider("json", {
      triggerCharacters: ['"', ".", " ", "!", "&", "|", "("],
      provideCompletionItems: (asked, position) => {
        if (asked !== current) return { suggestions: [] };
        const found = completionAt(
          asked.getValueInRange({
            startLineNumber: position.lineNumber,
            startColumn: 1,
            endLineNumber: position.lineNumber,
            endColumn: position.column,
          }),
        );
        if (!found) return { suggestions: [] };
        const range = {
          startLineNumber: position.lineNumber,
          startColumn: position.column - found.replaces,
          endLineNumber: position.lineNumber,
          endColumn: position.column,
        };
        const [offered, kind]: [
          readonly Suggestion[],
          languages.CompletionItemKind,
        ] =
          found.property === "command"
            ? [commandSuggestions(workbench.commands.all()), kinds.Function]
            : [whenSuggestions(workbench.keys.registry.all()), kinds.Variable];
        return {
          suggestions: offered.map(({ label, detail }) => ({
            label,
            detail,
            kind,
            insertText: label,
            range,
          })),
        };
      },
    });
    return () => {
      provider.dispose();
    };
  }, [file, workbench]);

  return <div ref={host} className="h-full w-full" />;
}
