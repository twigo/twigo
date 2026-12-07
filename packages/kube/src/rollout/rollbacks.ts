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
  | { readonly state: "replaced" }
  | {
      readonly state: "answered";
      readonly answer: RollbackPreviewed;
      /** Whether a plan of this preview runs: the engine plans a preview once. */
      readonly planning: boolean;
    };

/**
 * The dry run of each rollback tab, by the tab's URI. The core keeps one
 * preview per object, so a preview of a workload replaces the one the engine
 * holds for it, whichever revision it was for: the tabs of one workload
 * replace each other, and the one a newer ask took the place of shows it.
 */
export class Rollbacks {
  readonly changes = new Changes();
  readonly #previews = new Map<string, Rollback>();
  /** The newest ask of each tab: an answer of an older one, or of a tab closed since, is dropped. */
  readonly #asked = new Map<
    string,
    {
      readonly ticket: number;
      readonly request: RollbackRequest;
      readonly workload: string;
    }
  >();
  /** The newest ask of each workload, by whichever tab. */
  readonly #newest = new Map<string, number>();
  #tickets = 0;

  constructor(private readonly backend: Backend) {}

  get(uri: string): Rollback | undefined {
    return this.#previews.get(uri);
  }

  async ask(uri: string, request: RollbackRequest): Promise<void> {
    const ticket = ++this.#tickets;
    const workload = workloadKey(request);
    this.#asked.set(uri, { ticket, request, workload });
    this.#newest.set(workload, ticket);
    for (const [other, theirs] of this.#asked) {
      const held = this.#previews.get(other);
      if (
        other !== uri &&
        theirs.workload === workload &&
        held?.state === "answered" &&
        held.answer.state === "ready"
      )
        this.#set(other, { state: "replaced" });
    }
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
    if (this.#asked.get(uri)?.ticket !== ticket) return;
    const superseded = (this.#newest.get(workload) ?? 0) > ticket;
    this.#set(
      uri,
      superseded && next.state === "answered" && next.answer.state === "ready"
        ? { state: "replaced" }
        : next,
    );
  }

  /** Asks the tab's dry run again, unless the tab has closed. */
  again(uri: string): void {
    const asked = this.#asked.get(uri);
    if (asked) void this.ask(uri, asked.request);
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
    const asked = this.#asked.get(uri);
    this.#asked.delete(uri);
    if (
      asked &&
      ![...this.#asked.values()].some(
        ({ workload }) => workload === asked.workload,
      )
    )
      this.#newest.delete(asked.workload);
    if (this.#previews.delete(uri)) this.changes.emit();
  }

  #set(uri: string, preview: Rollback): void {
    this.#previews.set(uri, preview);
    this.changes.emit();
  }
}

function workloadKey({ space, target }: RollbackRequest): string {
  const { gvr, namespace, name } = target;
  return JSON.stringify([space, gvr.group, gvr.resource, namespace, name]);
}
