/**
 * The element of each drawn editor that takes its focus, by the editor's URI:
 * the root the editor's scope sits on, which holds the keys the scope sets
 * only while the focus is inside it (ARCHITECTURE 5.1). A provider's `focus`
 * gives the editor its root; an editor that has just come has none drawn yet,
 * and takes the focus once it is.
 */
export class EditorRoots {
  readonly #elements = new Map<string, HTMLElement>();
  readonly #focusing = new Set<string>();

  attach(uri: string, element: HTMLElement): () => void {
    this.#elements.set(uri, element);
    if (this.#focusing.delete(uri)) element.focus();
    return () => {
      if (this.#elements.get(uri) === element) this.#elements.delete(uri);
    };
  }

  /** Gives the root the keyboard focus if it is drawn. */
  focus(uri: string): void {
    this.#elements.get(uri)?.focus();
  }

  /** Gives the root the keyboard focus as an editor that has just come takes it: now if the root is drawn, else once it is. */
  focusOnceDrawn(uri: string): void {
    const element = this.#elements.get(uri);
    if (element) element.focus();
    else this.#focusing.add(uri);
  }

  closed(uri: string): void {
    this.#focusing.delete(uri);
  }
}
