import {
  toIpcError,
  type Backend,
  type IpcError,
  type RollbackPreviewed,
  type RollbackRequest,
} from "@twigo/protocol";
import { Changes } from "@twigo/workbench";

export type Rollback =
  | { readonly state: "running" }
  | { readonly state: "failed"; readonly error: IpcError }
  | {
      readonly state: "answered";
      readonly answer: RollbackPreviewed;
      /** Whether a plan of this preview runs: the engine plans a preview once. */
      readonly planning: boolean;
    };

/**
 * The dry run of each rollback tab, by the tab's URI. The engine keeps what a
 * preview prepared under its id until a plan takes it, and a newer preview of
 * the workload replaces it, so the answer held here is the newest one asked.
 */
export class Rollbacks {
  readonly changes = new Changes();
  readonly #previews = new Map<string, Rollback>();
  /** The newest ask of each tab: an answer of an older one, or of a tab closed since, is dropped. */
  readonly #asked = new Map<string, number>();
  #tickets = 0;

  constructor(private readonly backend: Backend) {}

  get(uri: string): Rollback | undefined {
    return this.#previews.get(uri);
  }

  async ask(uri: string, request: RollbackRequest): Promise<void> {
    const asked = ++this.#tickets;
    this.#asked.set(uri, asked);
    this.#set(uri, { state: "running" });
    let next: Rollback;
    try {
      next = {
        state: "answered",
        answer: await this.backend.invoke("rollback_preview", request),
        planning: false,
      };
    } catch (error) {
      next = { state: "failed", error: toIpcError(error) };
    }
    if (this.#asked.get(uri) === asked) this.#set(uri, next);
  }

  /** A plan of the tab's preview `answer` starts or ends; one of an older preview is nothing. */
  planning(uri: string, answer: RollbackPreviewed, planning: boolean): void {
    const last = this.#previews.get(uri);
    if (
      last?.state !== "answered" ||
      last.answer !== answer ||
      last.planning === planning
    )
      return;
    this.#set(uri, { ...last, planning });
  }

  closed(uri: string): void {
    this.#asked.delete(uri);
    if (this.#previews.delete(uri)) this.changes.emit();
  }

  #set(uri: string, preview: Rollback): void {
    this.#previews.set(uri, preview);
    this.changes.emit();
  }
}
