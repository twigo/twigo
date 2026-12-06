import {
  toIpcError,
  type ApplyPreviewed,
  type ApplyRequest,
  type Backend,
  type DraftId,
  type IpcError,
  type OpenedEdit,
} from "@twigo/protocol";
import { Changes } from "@twigo/workbench";
import { parseManifest } from "./object";

export interface Subject {
  readonly space: string;
  readonly opened: OpenedEdit | null;
  readonly text: string;
  readonly draft?: DraftId;
}

export interface Failure {
  readonly message: string;
  readonly at?: { readonly line: number; readonly column: number };
  /** The refusal that failed the preview, with its code; a text that does not parse has none. */
  readonly error?: IpcError;
}

export type Preview =
  | { readonly state: "running" }
  | ({ readonly state: "failed" } & Failure)
  | {
      readonly state: "answered";
      readonly answer: ApplyPreviewed;
      readonly subject: Subject;
      readonly forced: boolean;
      /** The conflicting fields the person gave up, as the engine names them. */
      readonly dropped: readonly string[];
      /** Whether the diff tab that a ready answer needs was opened for the person. */
      readonly shown: boolean;
      /** Whether a plan of this preview runs: the engine plans a preview once. */
      readonly planning: boolean;
    };

export type Answered = Extract<Preview, { readonly state: "answered" }>;

/**
 * Each editor's last preview, by its URI. The engine keeps what a preview
 * prepared under its id for the window, and a newer preview of the object
 * replaces it, so a preview here is the newest one asked.
 */
export class Previews {
  readonly changes = new Changes();
  readonly #previews = new Map<string, Preview>();
  /** The ticket of each editor's newest ask, which an answer must still hold to count; tickets never repeat, so a clear takes the entry away. */
  readonly #asked = new Map<string, number>();
  #tickets = 0;

  constructor(private readonly backend: Backend) {}

  get(editor: string): Preview | undefined {
    return this.#previews.get(editor);
  }

  /** The answer, unless a newer preview or a clear came while it was asked: that one has the last word. */
  async run(
    editor: string,
    subject: Subject,
    choices: { force?: boolean; drop?: readonly string[] } = {},
  ): Promise<Preview | undefined> {
    const asked = ++this.#tickets;
    this.#asked.set(editor, asked);
    const parsed = parseManifest(subject.text);
    if (!parsed.ok) {
      return this.#set(editor, {
        state: "failed",
        message: parsed.message,
        at: { line: parsed.line, column: parsed.column },
      });
    }
    this.#set(editor, { state: "running" });
    const request: ApplyRequest = {
      space: subject.space,
      opened: subject.opened,
      edited: parsed.object,
      force: choices.force ?? false,
      drop: [...(choices.drop ?? [])],
      ...(subject.draft !== undefined && { draft: subject.draft }),
    };
    let next: Preview;
    try {
      const answer = await this.backend.invoke("apply_preview", request);
      next = {
        state: "answered",
        answer,
        subject,
        forced: request.force,
        dropped: request.drop,
        shown: false,
        planning: false,
      };
    } catch (error) {
      const ipc = toIpcError(error);
      next = { state: "failed", message: ipc.message, error: ipc };
    }
    if (this.#asked.get(editor) !== asked) return undefined;
    return this.#set(editor, next);
  }

  async again(
    editor: string,
    choices: { force?: boolean; drop?: readonly string[] },
  ): Promise<Preview | undefined> {
    const last = this.#previews.get(editor);
    if (last?.state !== "answered") return undefined;
    return this.run(editor, last.subject, {
      force: choices.force ?? last.forced,
      drop: choices.drop ?? last.dropped,
    });
  }

  /**
   * The editor's text changed. What was a bar's matter, a refusal or an
   * answer about the old text, goes; a ready diff stays to be read, and says
   * its text is old.
   */
  edited(editor: string): void {
    const last = this.#previews.get(editor);
    if (last && !(last.state === "answered" && last.answer.state === "ready"))
      this.clear(editor);
  }

  shown(editor: string): void {
    const last = this.#previews.get(editor);
    if (last?.state !== "answered" || last.shown) return;
    this.#set(editor, { ...last, shown: true });
  }

  /** A plan of the editor's preview `answer` starts or ends; one of an older preview is nothing. */
  planning(editor: string, answer: ApplyPreviewed, planning: boolean): void {
    const last = this.#previews.get(editor);
    if (
      last?.state !== "answered" ||
      last.answer !== answer ||
      last.planning === planning
    )
      return;
    this.#set(editor, { ...last, planning });
  }

  clear(editor: string): void {
    this.#asked.delete(editor);
    if (this.#previews.delete(editor)) this.changes.emit();
  }

  #set(editor: string, preview: Preview): Preview {
    this.#previews.set(editor, preview);
    this.changes.emit();
    return preview;
  }
}
