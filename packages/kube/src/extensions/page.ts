import type { ExtensionPreview, PreviewExtension } from "@twigo/protocol";
import { Changes, type Workbench } from "@twigo/workbench";

/** What a tab of the Extensions page keeps while it is open. */
export interface PageState {
  /** The words of the search. */
  readonly typed: string;
  /** The extension whose page stands in the list's place. */
  readonly opened: string | undefined;
  /** Installed from the tab since it opened, whose cards stay where they were pressed. */
  readonly added: ReadonlySet<string>;
}

const FRESH: PageState = { typed: "", opened: undefined, added: new Set() };

/** What a preview answered last: undefined while the first answer is on its way, null where there is nothing to show. */
type Answer = ExtensionPreview | null | undefined;

/** The state of the Extensions page by its tab's address, and the previews its cards asked for. */
export class ExtensionPages {
  readonly changes = new Changes();
  readonly #states = new Map<string, PageState>();
  readonly #previews = new Map<string, Map<string, { answer: Answer }>>();
  #forgotten = 0;

  constructor(
    private readonly workbench: Pick<Workbench, "backend" | "report">,
  ) {}

  get(uri: string): PageState {
    return this.#states.get(uri) ?? FRESH;
  }

  set(uri: string, change: Partial<PageState>): void {
    this.#states.set(uri, { ...this.get(uri), ...change });
    this.changes.emit();
  }

  /** The preview of `asked`, a `PreviewExtension` as JSON. */
  preview(uri: string, asked: string): Answer {
    return this.#previews.get(uri)?.get(asked)?.answer;
  }

  /** Asks for a preview; the answer before stays until the new one comes. */
  ask(uri: string, asked: string): void {
    const previews =
      this.#previews.get(uri) ?? new Map<string, { answer: Answer }>();
    this.#previews.set(uri, previews);
    const last = { answer: previews.get(asked)?.answer };
    previews.set(asked, last);
    const take = (preview: ExtensionPreview | null) => {
      last.answer = preview;
      this.changes.emit();
    };
    this.workbench.backend
      .invoke("extension_preview", JSON.parse(asked) as PreviewExtension)
      .then(take, (error: unknown) => {
        this.workbench.report(error);
        take(null);
      });
  }

  close(uri: string): void {
    this.#states.delete(uri);
    this.#previews.delete(uri);
  }

  /** How many times the previews were dropped, after which each is to be asked anew. */
  get forgotten(): number {
    return this.#forgotten;
  }

  /** Drops the previews, which may show a cluster that a context reaches no more. */
  forgetPreviews(): void {
    this.#previews.clear();
    this.#forgotten += 1;
    this.changes.emit();
  }
}
