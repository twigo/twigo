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
  readonly previewed: boolean;
}

/**
 * The agent's drafts the window has opened as editors, by the editor's URI
 * (ARCHITECTURE 4.3): what `draft_open` answered, asked once while the window
 * keeps it, and whether the draft has ended since. The text the person works
 * on is the editor's working copy.
 */
export class DraftEdits {
  readonly changes = new Changes();
  readonly #drafts = new Map<string, Loaded<Proposal>>();
  /** Drafts that ended while `draft_open` was in flight, which its answer opens as ended. */
  readonly #ending = new Set<string>();
  /** Drafts whose editor closed while they were open, their text kept for the editor to come back. */
  readonly #unshown = new Set<string>();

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
      void this.retry(uri);
    });
  }

  get(uri: string): Loaded<Proposal> | undefined {
    return this.#drafts.get(uri);
  }

  proposal(uri: string): Proposal | undefined {
    const draft = this.#drafts.get(uri);
    return draft?.state === "ready" ? draft.value : undefined;
  }

  /** Asks the core for the draft's edit, unless this window has it, and takes it up as the editor's copy. */
  async open(uri: string): Promise<void> {
    const id = parseDraftUri(uri)?.id;
    this.#unshown.delete(uri);
    if (id === undefined || this.#drafts.has(uri)) return;
    this.#drafts.set(uri, { state: "loading" });
    this.changes.emit();
    try {
      this.#took(uri, await this.backend.invoke("draft_open", { id }));
    } catch (error) {
      this.#ending.delete(uri);
      if (this.#unshown.has(uri)) this.#forget(uri);
      else this.#drafts.set(uri, { state: "failed", error: toIpcError(error) });
    }
    this.changes.emit();
  }

  /** Asks again for a draft that failed to open, as showing its editor or opening it again does, unless the core said it ended. */
  async retry(uri: string): Promise<void> {
    const draft = this.#drafts.get(uri);
    if (draft?.state !== "failed" || draft.error.code === "draft.gone") return;
    this.#drafts.delete(uri);
    await this.open(uri);
  }

  /** The draft is gone from the core: what is typed stays to be read, and nothing of it can go, unless no editor is left to read it. */
  end(uri: string): void {
    const draft = this.#drafts.get(uri);
    if (draft?.state === "loading") {
      this.#ending.add(uri);
      return;
    }
    if (draft?.state !== "ready" || draft.value.ended) return;
    if (this.#unshown.has(uri)) {
      this.#forget(uri);
      return;
    }
    this.#drafts.set(uri, {
      state: "ready",
      value: { ...draft.value, ended: true },
    });
    this.changes.emit();
  }

  editorsOf(id: DraftId): readonly string[] {
    return [...this.#drafts.keys()].filter(
      (uri) => parseDraftUri(uri)?.id === id,
    );
  }

  /** Whether this is the first time the editor asks, for the preview that comes as the draft opens. */
  takePreview(uri: string): boolean {
    const draft = this.#drafts.get(uri);
    if (draft?.state !== "ready" || draft.value.previewed || draft.value.ended)
      return false;
    this.#drafts.set(uri, {
      state: "ready",
      value: { ...draft.value, previewed: true },
    });
    return true;
  }

  /** An ended draft and one that failed to open have nothing left to keep when their editor closes, and an open one keeps the person's text for the editor to come back. */
  #closed(uri: string): void {
    const draft = this.#drafts.get(uri);
    if (draft === undefined) return;
    if (
      draft.state === "failed" ||
      (draft.state === "ready" && draft.value.ended)
    ) {
      this.#forget(uri);
    } else {
      this.#unshown.add(uri);
    }
  }

  #forget(uri: string): void {
    this.#drafts.delete(uri);
    this.#unshown.delete(uri);
    this.copies.forget(uri);
  }

  #took(uri: string, opened: DraftOpened): void {
    const ended = this.#ending.delete(uri);
    if (ended && this.#unshown.has(uri)) {
      this.#forget(uri);
      return;
    }
    const text = yamlOfObject(opened.edited);
    this.copies.propose(uri, opened.space, opened.opened, text);
    this.#drafts.set(uri, {
      state: "ready",
      value: {
        label: opened.label,
        name: nameOf(opened) ?? "Proposal",
        namespace: namespaceOf(opened),
        text,
        target: opened.opened?.target,
        kind: kindOf(opened.edited),
        ended,
        previewed: false,
      },
    });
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
