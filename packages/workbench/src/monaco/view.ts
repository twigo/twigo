import { useEffect, useRef, type RefObject } from "react";
import type { EditorBuffer, EditorBuffers } from "../editors/buffers";
import type { EditorFocus } from "../editors/focus";
import { editor, textOptions } from ".";

export interface TextViewOptions {
  /** The editor's URI, which its buffer is kept by. */
  readonly uri: string;
  /** The text to show; one that differs from the model's replaces it and leaves the cursor and scroll where they were. */
  readonly text: string;
  /** Makes the editor's model from its first text. */
  readonly makeModel: (text: string) => editor.ITextModel;
  readonly readOnly?: boolean;
  /** What this editor takes beside what every text editor does. */
  readonly options?: editor.IStandaloneEditorConstructionOptions;
  /**
   * Keeps the model, cursor, scroll and undo while the editor is not shown.
   * Without it they go with the view, as in a read-only viewer.
   */
  readonly buffers?: Pick<EditorBuffers, "buffer">;
  /**
   * Where the view takes the editor's focus, and gives it to the next view
   * when it goes holding it. Without it the view is no editor's target, as a
   * read-only viewer's.
   */
  readonly focus?: Pick<EditorFocus, "register" | "request">;
  /** The person changed the text; a text set from `text` is no change. */
  readonly onChange?: (text: string) => void;
  /** Wires what the editor adds to each view it gets, and returns what undoes it as the view goes. */
  readonly onView?: (
    view: editor.IStandaloneCodeEditor,
    model: editor.ITextModel,
  ) => () => void;
}

export interface TextView {
  /** Where the view goes. */
  readonly host: RefObject<HTMLDivElement | null>;
  readonly model: RefObject<editor.ITextModel | undefined>;
  readonly view: RefObject<editor.IStandaloneCodeEditor | undefined>;
}

/**
 * A Monaco view of a text editor's model, as the YAML and the JSON editors
 * make it (ARCHITECTURE 4.6): the options every text editor takes, the
 * buffer that outlives the view, and the focus that a view made again while
 * it holds the focus hands to the next. Only an editor on screen calls it:
 * Monaco sends a typed key to whichever view says it has the focus, and in
 * WebKit a view whose panel left the page goes on saying so.
 */
export function useTextView({
  uri,
  text,
  makeModel,
  readOnly = false,
  options,
  buffers,
  focus,
  onChange,
  onView,
}: TextViewOptions): TextView {
  const host = useRef<HTMLDivElement>(null);
  const model = useRef<editor.ITextModel>(undefined);
  const view = useRef<editor.IStandaloneCodeEditor>(undefined);
  const latest = useRef({ text, makeModel, options, onChange, onView });
  const setting = useRef(false);
  useEffect(() => {
    latest.current = { text, makeModel, options, onChange, onView };
  });

  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const make = (): EditorBuffer => ({
      model: latest.current.makeModel(latest.current.text),
      view: null,
    });
    const buffer = buffers ? buffers.buffer(uri, make) : make();
    const created = buffer.model;
    const instance = editor.create(element, {
      model: created,
      readOnly,
      automaticLayout: true,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      ...textOptions(),
      lineNumbersMinChars: 3,
      renderLineHighlight: "none",
      tabSize: 2,
      insertSpaces: true,
      detectIndentation: false,
      // Quick suggestions in strings also offer the document's words, and
      // Enter then replaces what was typed with one.
      wordBasedSuggestions: "off",
      ...latest.current.options,
    });
    if (buffer.view) instance.restoreViewState(buffer.view);
    model.current = created;
    view.current = instance;
    const unfocus = focus?.register(uri, {
      focus: () => {
        instance.focus();
        // In WebKit a panel that moved leaves Monaco sure it has the focus,
        // and `focus` then only corrects that belief.
        if (!element.contains(element.ownerDocument.activeElement)) {
          instance.focus();
        }
      },
    });
    const content = created.onDidChangeContent(() => {
      if (!setting.current) latest.current.onChange?.(created.getValue());
    });
    const added = latest.current.onView?.(instance, created);
    return () => {
      const held = element.contains(element.ownerDocument.activeElement);
      buffer.view = instance.saveViewState();
      unfocus?.();
      added?.();
      content.dispose();
      instance.dispose();
      if (!buffers) created.dispose();
      // A view replaced while it holds the focus hands it to the next.
      if (held) focus?.request(uri);
      model.current = undefined;
      view.current = undefined;
    };
  }, [uri, readOnly, buffers, focus]);

  useEffect(() => {
    const current = model.current;
    if (!current || current.getValue() === text) return;
    // `setValue` puts the cursor back at the start.
    const where = view.current?.saveViewState();
    setting.current = true;
    current.setValue(text);
    setting.current = false;
    if (where) view.current?.restoreViewState(where);
  }, [text]);

  return { host, model, view };
}
