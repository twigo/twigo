import { useEffect, useState } from "react";
import {
  useEditorShown,
  type EditorBuffers,
  type EditorFocus,
} from "@twigo/workbench";
import { useTextView } from "@twigo/workbench/monaco/view";
import type {
  IKeyboardEvent,
  IPosition,
  Selection,
} from "monaco-editor/editor";
import { editor, KeyCode, MarkerSeverity, setSchema, Uri } from "./monaco";
import { topKeyMarks } from "./landmarks";
import { statusLines } from "./object";
import { landmarksOf, outlineOf, pathAt, type Entry } from "./outline";
import {
  refusesStatus,
  type Place,
  type Span,
  type StatusBlock,
  type StatusKey,
} from "./statusLock";

/** A place in the text that does not parse, 1-based. */
export interface TextError {
  readonly message: string;
  readonly line: number;
  readonly column: number;
}

export interface YamlEditorProps {
  /** The editor's URI, which names its model: one editor, one model. */
  readonly uri: string;
  readonly text: string;
  readonly readOnly?: boolean;
  readonly onChange?: (text: string) => void;
  /** `status` is the server's where the resource has a `status` subresource. */
  readonly statusLocked?: boolean;
  readonly schema?: { readonly source: string; readonly schema: object };
  readonly error?: TextError;
  /**
   * Keeps the editor's model, cursor, scroll and undo while it is not shown.
   * Without it they go with the view, as in a read-only viewer.
   */
  readonly buffers?: EditorBuffers;
  /**
   * Makes the view the editor's focus target and hands the focus it holds to
   * the next view. Without it the view is no editor's target, as in a
   * read-only viewer.
   */
  readonly focus?: EditorFocus;
}

const STATUS_IS_THE_SERVERS = {
  value: "`status` is the server's: Twigo does not send it.",
};

const MARKER_OWNER = "twigo";

const MAC = navigator.userAgent.includes("Mac");

const placeOf = ({ lineNumber, column }: IPosition): Place => ({
  line: lineNumber,
  column,
});

const spanOf = (selection: Selection): Span => ({
  start: placeOf(selection.getStartPosition()),
  end: placeOf(selection.getEndPosition()),
});

/** The top-level keys at weight 600 and the `managedFields` block in support, by their classes in `monaco.css`. */
function landmarks(
  outline: readonly Entry[],
  model: editor.ITextModel,
): editor.IModelDeltaDecoration[] {
  const { keys, managed } = landmarksOf(outline);
  return [
    ...topKeyMarks(keys, model),
    ...(managed
      ? [
          {
            range: {
              startLineNumber: managed.from,
              startColumn: 1,
              endLineNumber: managed.to,
              endColumn: model.getLineMaxColumn(managed.to),
            },
            options: { inlineClassName: "twigo-yaml-support" },
          },
        ]
      : []),
  ];
}

function undoes(event: IKeyboardEvent): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    (event.keyCode === KeyCode.KeyZ || event.keyCode === KeyCode.KeyY)
  );
}

/** The keys that delete at the cursor: Backspace and Delete with any word or line modifier, and macOS's Ctrl+H, Ctrl+D and Ctrl+K. */
function deletes(event: IKeyboardEvent): "backwards" | "forwards" | undefined {
  if (event.keyCode === KeyCode.Backspace) return "backwards";
  if (event.keyCode === KeyCode.Delete) return "forwards";
  if (!MAC || !event.ctrlKey || event.metaKey || event.altKey) return undefined;
  if (event.keyCode === KeyCode.KeyH) return "backwards";
  if (event.keyCode === KeyCode.KeyD || event.keyCode === KeyCode.KeyK)
    return "forwards";
  return undefined;
}

/** What Monaco does to the text after it reads a key that does other than type; `undo` stands for undo and redo. */
function commandOf(event: IKeyboardEvent): StatusKey | "undo" | undefined {
  if (undoes(event)) return "undo";
  const deleting = deletes(event);
  if (deleting) return deleting;
  const command = event.metaKey || event.ctrlKey;
  if (
    command &&
    !event.altKey &&
    !event.shiftKey &&
    event.keyCode === KeyCode.KeyX
  )
    return "cut";
  if (event.altKey && !command && !event.shiftKey) {
    if (event.keyCode === KeyCode.DownArrow) return "moveDown";
    if (event.keyCode === KeyCode.UpArrow) return "moveUp";
  }
  if (
    MAC &&
    event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    event.keyCode === KeyCode.KeyJ
  )
    return "join";
  return undefined;
}

/** Whether the key types a character over the selection. */
function typesCharacter(event: IKeyboardEvent): boolean {
  return (
    event.browserEvent.key.length === 1 && !event.metaKey && !event.ctrlKey
  );
}

/**
 * The YAML editor, bundled locally and loaded on its first use (ARCHITECTURE
 * 4.6), on the app's light or dark theme. Its text lives in the editor's
 * working copy and its model in `buffers`, so this keeps nothing of its own.
 * Only an editor on screen has a Monaco view ({@link useTextView}).
 */
export default function YamlEditor(props: YamlEditorProps) {
  return useEditorShown() ? <ShownYamlEditor {...props} /> : null;
}

function ShownYamlEditor({
  uri,
  text,
  readOnly = false,
  onChange,
  statusLocked = false,
  schema,
  error,
  buffers,
  focus,
}: YamlEditorProps) {
  const [path, setPath] = useState<readonly string[]>([]);
  const { host, model, view } = useTextView({
    uri,
    text,
    makeModel: (first) =>
      editor.createModel(
        first,
        "yaml",
        Uri.from({ scheme: "twigo-edit", path: `/${uri}` }),
      ),
    readOnly,
    // A YAML key being typed tokenizes as a plain scalar, which is a string.
    options: { quickSuggestions: { strings: true } },
    ...(buffers && { buffers }),
    ...(focus && { focus }),
    ...(onChange && { onChange }),
    onView: (instance, created) => {
      let outlined: { version: number; entries: readonly Entry[] } | undefined;
      const outline = () => {
        const version = created.getVersionId();
        if (outlined?.version !== version) {
          outlined = { version, entries: outlineOf(created.getValue()) };
        }
        return outlined.entries;
      };
      const marks = instance.createDecorationsCollection(
        landmarks(outline(), created),
      );
      const follow = () => {
        const line = instance.getPosition()?.lineNumber;
        const next = line === undefined ? [] : pathAt(outline(), line);
        setPath((now) =>
          now.length === next.length && now.every((key, i) => key === next[i])
            ? now
            : next,
        );
      };
      follow();
      const content = created.onDidChangeContent(() => {
        marks.set(landmarks(outline(), created));
        follow();
      });
      const moved = instance.onDidChangeCursorPosition(follow);
      return () => {
        content.dispose();
        moved.dispose();
      };
    },
  });

  useEffect(() => {
    const current = model.current;
    if (!current || !schema) return;
    void setSchema(current.uri, schema.source, schema.schema);
    return () => {
      void setSchema(current.uri, schema.source, undefined);
    };
  }, [uri, readOnly, schema, model]);

  useEffect(() => {
    const current = model.current;
    const instance = view.current;
    if (!current || !instance || readOnly || !statusLocked) return;
    let range = statusLines(current.getValue());
    let known = current.getVersionId();
    const block = (): StatusBlock | undefined => {
      if (current.getVersionId() !== known) {
        range = statusLines(current.getValue());
        known = current.getVersionId();
      }
      return (
        range && { ...range, endColumn: current.getLineMaxColumn(range.to) }
      );
    };
    const refuses = (key: StatusKey): boolean => {
      const found = block();
      return (
        found !== undefined &&
        refusesStatus(
          found,
          (instance.getSelections() ?? []).map(spanOf),
          key,
          (line) => current.getLineMaxColumn(line),
        )
      );
    };
    const lock = () => {
      instance.updateOptions({
        readOnly: refuses("type"),
        readOnlyMessage: STATUS_IS_THE_SERVERS,
      });
    };
    lock();
    // Monaco reads a key after this does, and a read-only editor refuses
    // undo and redo along with typing, so a key sets the lock for itself,
    // and the cursor's lock comes back once Monaco has acted.
    const hold = (key: StatusKey | "undo") => {
      instance.updateOptions({
        readOnly: key === "undo" ? false : refuses(key),
        readOnlyMessage: STATUS_IS_THE_SERVERS,
      });
      setTimeout(lock, 0);
    };
    const keys = instance.onKeyDown((event) => {
      const command = commandOf(event);
      if (command !== undefined) hold(command);
      else if (typesCharacter(event)) hold("replace");
    });
    const paste = (event: ClipboardEvent) => {
      if (!event.clipboardData?.getData("text/plain").endsWith("\n")) {
        hold("replace");
      }
    };
    const element = host.current;
    element?.addEventListener("paste", paste, true);
    const composing = instance.onDidCompositionStart(() => {
      instance.updateOptions({
        readOnly: refuses("replace"),
        readOnlyMessage: STATUS_IS_THE_SERVERS,
      });
    });
    const composed = instance.onDidCompositionEnd(lock);
    const selection = instance.onDidChangeCursorSelection(lock);
    const content = current.onDidChangeContent(lock);
    return () => {
      keys.dispose();
      element?.removeEventListener("paste", paste, true);
      composing.dispose();
      composed.dispose();
      selection.dispose();
      content.dispose();
      instance.updateOptions({ readOnly: false });
    };
  }, [uri, readOnly, statusLocked, host, model, view]);

  useEffect(() => {
    const current = model.current;
    if (!current) return;
    editor.setModelMarkers(
      current,
      MARKER_OWNER,
      error
        ? [
            {
              severity: MarkerSeverity.Error,
              message: error.message,
              startLineNumber: error.line,
              startColumn: error.column,
              endLineNumber: error.line,
              endColumn: error.column + 1,
            },
          ]
        : [],
    );
  }, [uri, readOnly, error, model]);

  return (
    <div className="flex h-full w-full flex-col">
      <CursorPath path={path} />
      <div ref={host} className="min-h-0 w-full flex-1" />
    </div>
  );
}

/** The path to the line under the cursor, in the place a sticky-scroll band would take; the last key stays whole when the rest is cut. */
function CursorPath({ path }: { path: readonly string[] }) {
  const last = path[path.length - 1];
  const above = path.slice(0, -1);
  return (
    <div
      className="flex h-6 flex-none items-center border-b border-border-subtle px-3 text-xs text-support"
      title={path.join(" › ")}
    >
      {above.length > 0 && (
        <>
          <span className="truncate">{above.join(" › ")}</span>
          <span className="flex-none px-1">›</span>
        </>
      )}
      {last !== undefined && <span className="flex-none">{last}</span>}
    </div>
  );
}
