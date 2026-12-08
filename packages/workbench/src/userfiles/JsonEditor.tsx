import { useEffect } from "react";
import type { UserFile } from "@twigo/protocol";
import type { LocatedProblem } from "../keybindings/user";
import { pageAddress } from "../editors/address";
import {
  editor,
  languages,
  MarkerSeverity,
  setJsonSchema,
  Uri,
} from "../monaco";
import { useTextView } from "../monaco/view";
import { useEditorShown, useWorkbench } from "../react";
import {
  commandSuggestions,
  completionAt,
  whenSuggestions,
  type Suggestion,
} from "./schemas";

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
 * service of the files and its model in the workbench's buffers, so this
 * keeps nothing of its own. Only an editor on screen has a Monaco view, as
 * the YAML editor's.
 */
export default function JsonEditor(props: JsonEditorProps) {
  return useEditorShown() ? <ShownJsonEditor {...props} /> : null;
}

function ShownJsonEditor({ file, text, problems }: JsonEditorProps) {
  const workbench = useWorkbench();
  const { userFiles, buffers } = workbench;
  const { host, model } = useTextView({
    uri: pageAddress(file),
    text,
    makeModel: (first) =>
      editor.createModel(
        first,
        "json",
        Uri.from({ scheme: "twigo-edit", path: `/${file}.json` }),
      ),
    options: {
      quickSuggestions: { strings: true, comments: false, other: true },
    },
    buffers,
    onChange: (changed) => {
      userFiles.edit(file, changed);
    },
  });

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
  }, [file, userFiles, workbench, model]);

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
  }, [file, text, problems, model]);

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
  }, [file, workbench, model]);

  return <div ref={host} className="h-full w-full" />;
}
