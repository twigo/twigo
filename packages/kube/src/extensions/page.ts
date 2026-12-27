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

/** A preview asked for: undefined while it is on its way, null where there is nothing to show. */
type Asked = ExtensionPreview | null | undefined;

/** The state of the Extensions page by its tab's address, and the previews its cards asked for. */
export class ExtensionPages {
  readonly changes = new Changes();
  readonly #states = new Map<string, PageState>();
  readonly #previews = new Map<string, Map<string, Asked>>();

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

  preview(uri: string, key: string): Asked {
    return this.#previews.get(uri)?.get(key);
  }

  /** Asks for the preview the tab keeps under `key`, once. */
  ask(uri: string, key: string, request: PreviewExtension): void {
    const asked = this.#previews.get(uri) ?? new Map<string, Asked>();
    this.#previews.set(uri, asked);
    if (asked.has(key)) return;
    asked.set(key, undefined);
    const take = (preview: ExtensionPreview | null) => {
      asked.set(key, preview);
      this.changes.emit();
    };
    this.workbench.backend
      .invoke("extension_preview", request)
      .then(take, (error: unknown) => {
        this.workbench.report(error);
        take(null);
      });
  }

  close(uri: string): void {
    this.#states.delete(uri);
    this.#previews.delete(uri);
  }

  /** Drops the previews, which may show a cluster that a context reaches no more. */
  forgetPreviews(): void {
    this.#previews.clear();
    this.changes.emit();
  }
}
