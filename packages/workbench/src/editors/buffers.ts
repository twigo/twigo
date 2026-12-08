import type { editor } from "monaco-editor/editor";

/**
 * What Monaco keeps of a text editor while it is not shown: its model, whose
 * undo stack lives there, and the cursor and scroll of its view.
 */
export interface EditorBuffer {
  readonly model: editor.ITextModel;
  view: editor.ICodeEditorViewState | null;
}

/**
 * The buffer of each shown text editor, by its URI, so that cursor, scroll
 * and undo outlive the view that shows them, as on a switch between an
 * object's Overview and YAML or a tab moved to another group (ARCHITECTURE
 * 4.6). A buffer goes when its editor closes, its text staying wherever the
 * editor keeps it.
 */
export class EditorBuffers {
  readonly #buffers = new Map<string, EditorBuffer>();

  /** The editor's buffer, `make`d the first time it is shown. */
  buffer(uri: string, make: () => EditorBuffer): EditorBuffer {
    let buffer = this.#buffers.get(uri);
    if (!buffer) {
      buffer = make();
      this.#buffers.set(uri, buffer);
    }
    return buffer;
  }

  /** The editor's model, while it has a buffer. */
  model(uri: string): editor.ITextModel | undefined {
    return this.#buffers.get(uri)?.model;
  }

  /** The editor closed: its buffer goes. */
  closed(uri: string): void {
    this.#buffers.get(uri)?.model.dispose();
    this.#buffers.delete(uri);
  }
}
