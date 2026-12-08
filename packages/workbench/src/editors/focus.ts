/** What takes an editor's keyboard focus: an element, or the view of a text editor or a terminal. */
export interface FocusTarget {
  focus(): void;
  /** False while the target cannot take the focus yet, as a terminal that is not on the page: a request then waits for the next registration that can. */
  readonly ready?: boolean;
}

/**
 * What takes the focus of each editor while the editor draws it, by the
 * editor's URI (ARCHITECTURE 4.3): one target at a time, whichever the
 * editor registered last. The registry's `focus` asks for it as the editor
 * opens or its tab is pressed, and so do the commands that give an editor the
 * focus back.
 */
export class EditorFocus {
  readonly #targets = new Map<string, FocusTarget>();
  /** The editors asked for the focus before they had a target that could take it, with what held it then. */
  readonly #waiting = new Map<string, Element | null>();

  /**
   * Holds the target for as long as the editor draws it. An editor asked for
   * the focus meanwhile gets it, unless the focus has moved on since: a target
   * shows after its data arrives or its view loads, when the person may have
   * gone elsewhere.
   */
  register(uri: string, target: FocusTarget): () => void {
    this.#targets.set(uri, target);
    this.#serve(uri);
    return () => {
      if (this.#targets.get(uri) === target) this.#targets.delete(uri);
    };
  }

  /** Gives the editor the focus, or does when it has a target that can take it. */
  request(uri: string): void {
    this.#waiting.set(uri, document.activeElement);
    this.#serve(uri);
  }

  #serve(uri: string): void {
    const target = this.#targets.get(uri);
    if (!this.#waiting.has(uri) || !target || target.ready === false) return;
    const held = this.#waiting.get(uri);
    this.#waiting.delete(uri);
    if (document.activeElement === held) target.focus();
  }

  /** The editor closed: its target and a request for it go, so the next editor at its URI starts clean. */
  closed(uri: string): void {
    this.#targets.delete(uri);
    this.#waiting.delete(uri);
  }
}
