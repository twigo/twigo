import {
  toIpcError,
  type Backend,
  type DraftId,
  type DraftOpened,
  type ResourceRef,
} from "@twigo/protocol";
import { Changes } from "@twigo/workbench";
import type { Loaded } from "../discovery";
import { parseDraftUri } from "../uri";
import type { WorkingCopies } from "./copies";
import { kindOf, yamlOfObject } from "./object";

/** What a draft's editor knows of the proposal beside the copy that holds its text. */
export interface Proposal {
  readonly label: string;
  readonly name: string;
  /** None for a kind that lives in no namespace. */
  readonly namespace: string | undefined;
  /** The agent's text, which the copy's is measured against to tell that the person changed it. */
  readonly text: string;
  /** The object an update is of, which a lock on its version holds; none for a new one. */
  readonly target: ResourceRef | undefined;
  readonly kind: ReturnType<typeof kindOf>;
  /** Whether the core's draft is gone: applied, dismissed or ended by its client, its grant or its context. */
  readonly ended: boolean;
}

type Drafted = Omit<Proposal, "ended">;

interface Entry {
  loaded: Loaded<Drafted>;
  /** Also set while `draft_open` is in flight, which its answer then opens as ended. */
  ended: boolean;
  /** Whether the editor closed while the draft was open, its text kept for the editor to come back. */
  closed: boolean;
  previewed: boolean;
}

/**
 * The agent's drafts the window has opened as editors, by the editor's URI
 * (ARCHITECTURE 4.3): what `draft_open` answered, asked once while the window
 * keeps it, and whether the draft has ended since. The text the person works
 * on is the editor's working copy.
 */
export class DraftEdits {
  readonly changes = new Changes();
  readonly #entries = new Map<string, Entry>();
  readonly #forgotten: ((uri: string) => void)[] = [];

  constructor(
    private readonly backend: Backend,
    private readonly copies: WorkingCopies,
    editors: {
      onClose(listener: (uri: string) => void): void;
      onOpenedAgain(listener: (uri: string) => void): void;
    },
  ) {
    editors.onClose((uri) => {
      this.#closed(uri);
    });
    editors.onOpenedAgain((uri) => {
      void this.open(uri);
    });
  }

  get(uri: string): Loaded<Drafted> | undefined {
    return this.#entries.get(uri)?.loaded;
  }

  proposal(uri: string): Proposal | undefined {
    const entry = this.#entries.get(uri);
    return entry?.loaded.state === "ready"
      ? { ...entry.loaded.value, ended: entry.ended }
      : undefined;
  }

  /**
   * Asks the core for the draft's edit, unless this window has it, and takes
   * it up as the editor's copy. A draft that failed to open is asked again,
   * as showing its editor or opening it again does, unless the core said it
   * ended.
   */
  async open(uri: string): Promise<void> {
    const id = parseDraftUri(uri)?.id;
    if (id === undefined) return;
    const known = this.#entries.get(uri);
    if (known !== undefined) {
      known.closed = false;
      if (
        known.loaded.state !== "failed" ||
        known.loaded.error.code === "draft.gone"
      )
        return;
    }
    const entry: Entry = {
      loaded: { state: "loading" },
      ended: false,
      closed: false,
      previewed: false,
    };
    this.#entries.set(uri, entry);
    this.changes.emit();
    try {
      this.#took(uri, entry, await this.backend.invoke("draft_open", id));
    } catch (error) {
      entry.loaded = { state: "failed", error: toIpcError(error) };
      this.#settle(uri, entry);
    }
    this.changes.emit();
  }

  /** The draft is gone from the core: what is typed stays to be read, and nothing of it can go, unless no editor is left to read it. */
  end(uri: string): void {
    const entry = this.#entries.get(uri);
    if (entry === undefined || entry.ended) return;
    entry.ended = true;
    this.#settle(uri, entry);
    this.changes.emit();
  }

  editorsOf(id: DraftId): readonly string[] {
    return [...this.#entries.keys()].filter(
      (uri) => parseDraftUri(uri)?.id === id,
    );
  }

  /** Tells `listener` the URI of each draft this lets go of, which no editor shows any more. */
  onForget(listener: (uri: string) => void): void {
    this.#forgotten.push(listener);
  }

  /** Whether this is the first time the editor asks, for the preview that comes as the draft opens. */
  takePreview(uri: string): boolean {
    const entry = this.#entries.get(uri);
    if (entry?.loaded.state !== "ready" || entry.previewed || entry.ended)
      return false;
    entry.previewed = true;
    return true;
  }

  #closed(uri: string): void {
    const entry = this.#entries.get(uri);
    if (entry === undefined) return;
    entry.closed = true;
    this.#settle(uri, entry);
  }

  /**
   * Lets go of the draft, and of its copy, once its editor is closed and
   * nothing is left to read or to ask for: it ended or failed to open, and no
   * `draft_open` is in flight. An open one keeps the person's text for the
   * editor to come back.
   */
  #settle(uri: string, entry: Entry): boolean {
    const { state } = entry.loaded;
    if (
      !entry.closed ||
      state === "loading" ||
      !(entry.ended || state === "failed")
    )
      return false;
    this.#entries.delete(uri);
    this.copies.forget(uri);
    for (const listener of this.#forgotten) listener(uri);
    return true;
  }

  #took(uri: string, entry: Entry, opened: DraftOpened): void {
    const text = yamlOfObject(opened.edited);
    entry.loaded = {
      state: "ready",
      value: {
        label: opened.label,
        name: nameOf(opened) ?? "Proposal",
        namespace: namespaceOf(opened),
        text,
        target: opened.opened?.target,
        kind: kindOf(opened.edited),
      },
    };
    if (!this.#settle(uri, entry)) {
      this.copies.propose(uri, opened.space, opened.opened, text);
    }
  }
}

function nameOf({ opened, edited }: DraftOpened): string | undefined {
  if (opened !== null) return opened.target.name;
  const { metadata } = edited as { metadata?: { name?: unknown } };
  return typeof metadata?.name === "string" ? metadata.name : undefined;
}

function namespaceOf({ opened, edited }: DraftOpened): string | undefined {
  if (opened !== null) return opened.target.namespace ?? undefined;
  const { metadata } = edited as { metadata?: { namespace?: unknown } };
  return typeof metadata?.namespace === "string"
    ? metadata.namespace
    : undefined;
}
