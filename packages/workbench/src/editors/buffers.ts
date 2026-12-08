import type { editor } from "monaco-editor/editor";

/**
 * What Monaco keeps of a text editor while it is not shown: its model, whose
 * undo stack lives there, and the cursor and scroll of its view.
 */
export interface EditorBuffer {
  readonly model: editor.ITextModel;
  view: editor.ICodeEditorViewState | null;
  focus?: () => void;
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
  readonly #focusing = new Set<string>();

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

  /**
   * Gives the editor the keyboard focus, as a bar or a diff that had it goes:
   * now if the editor has a view, else when it has.
   */
  focus(uri: string): void {
    const focus = this.#buffers.get(uri)?.focus;
    if (focus) focus();
    else this.#focusing.add(uri);
  }

  /** Whether the editor was asked for focus while it had no view, which its new view takes. */
  takeFocus(uri: string): boolean {
    return this.#focusing.delete(uri);
  }

  /** The editor closed: its buffer goes. */
  closed(uri: string): void {
    this.#buffers.get(uri)?.model.dispose();
    this.#buffers.delete(uri);
    this.#focusing.delete(uri);
  }
}
