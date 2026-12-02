export interface Answered<S, C> {
  readonly snapshot: S;
  /** What the channel sent before the answer, in order: newer than the snapshot. */
  readonly early: readonly C[];
}

/**
 * A watch of the core: its subscription answers with the state as the core
 * held it, and its channel sends what changes. Tauri sends a channel's
 * messages apart from the command's response, so a change may arrive before
 * the answer; it is newer than the answer, and comes with it as `early`,
 * while the changes after it go to `change`.
 *
 * Rust cannot stop a watch, and nothing acknowledges one: a closed watch
 * hears no more, and one whose subscription failed hears what its channel
 * sends, since the follower Rust registered keeps the view current.
 */
export class Watch<S, C = S> {
  #closed = false;

  constructor(
    private readonly open: (onChange: (change: C) => void) => Promise<S>,
    private readonly change: (change: C) => void,
  ) {}

  get closed(): boolean {
    return this.#closed;
  }

  async start(): Promise<Answered<S, C>> {
    const early: C[] = [];
    let answered = false;
    try {
      const snapshot = await this.open((change) => {
        if (this.#closed) return;
        if (answered) this.change(change);
        else early.push(change);
      });
      answered = true;
      return { snapshot, early };
    } catch (error) {
      answered = true;
      for (const change of early) if (!this.#closed) this.change(change);
      throw error;
    }
  }

  close(): void {
    this.#closed = true;
  }
}

/** The state of a watch whose every message is the whole state: the last change before the answer, else the answer. */
export function newest<T>({ snapshot, early }: Answered<T, T>): T {
  return early[early.length - 1] ?? snapshot;
}
