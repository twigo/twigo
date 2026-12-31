import {
  toIpcError,
  type ActionForm,
  type ActionRequest,
  type Backend,
  type IpcError,
  type Plan,
  type PlanId,
} from "@twigo/protocol";
import type { Look } from "./service";

/** How long after a key in a field the form and the plan are asked again. */
export const TYPING_PAUSE_MS = 300;

export type ActionAsked = Omit<ActionRequest, "inputs">;

export interface SheetHost {
  readonly backend: Pick<Backend, "invoke">;
  readonly changed: () => void;
  readonly report: (error: unknown) => void;
  /** Asks what a context nobody marked is; whether it was marked. */
  readonly mark: (context: string) => Promise<boolean>;
  /** Asks to lift a context's lock; whether it was lifted. */
  readonly unlock: (context: string) => Promise<boolean>;
  /** The plan to run, or none where the person left the dialog. */
  readonly end: (
    answer: { plan: Plan; typed: string | undefined } | undefined,
  ) => void;
}

/**
 * The dialog of an extension's action (ARCHITECTURE 5.3): its form, and the
 * plan of what the form's values would write. Each change of a value asks the
 * form and then the plan anew, and only the last asked counts, whatever order
 * the answers come in: the plan on screen can be confirmed only while no newer
 * one is on its way.
 */
export class ActionSheet {
  #form: ActionForm | undefined;
  #plan: Plan | undefined;
  #refusal: IpcError | undefined;
  /** What the person touched, by the inputs' names. */
  #inputs: Readonly<Record<string, unknown>>;
  /** Counts the changes to what the plan is made for. */
  #revision = 0;
  /** The revision whose answer is on screen, a plan or why there is none. */
  #answered: number | undefined;
  #pause: ReturnType<typeof setTimeout> | undefined;
  #ended = false;

  constructor(
    readonly asked: ActionAsked,
    /** The action's own title, which stands until a plan asks its question. */
    readonly title: string,
    /** Whether the action has a form. */
    readonly asks: boolean,
    readonly look: Look,
    inputs: Readonly<Record<string, unknown>>,
    private readonly host: SheetHost,
  ) {
    this.#inputs = inputs;
  }

  get form(): ActionForm | undefined {
    return this.#form;
  }

  /** The last plan that came: while another is on its way, of values that are gone. */
  get plan(): Plan | undefined {
    return this.#plan;
  }

  get refusal(): IpcError | undefined {
    return this.#refusal;
  }

  get inputs(): Readonly<Record<string, unknown>> {
    return this.#inputs;
  }

  get pending(): boolean {
    return this.#answered !== this.#revision;
  }

  get confirmable(): boolean {
    return !this.#ended && !this.pending && this.#plan !== undefined;
  }

  open(): void {
    void this.#ask();
  }

  /** Takes a value the person gave an input; `typing` waits for a pause before it asks. */
  set(name: string, value: unknown, typing = false): void {
    if (this.#ended) return;
    this.#inputs = { ...this.#inputs, [name]: value };
    this.#outdate();
    if (typing) {
      this.#pause = setTimeout(() => {
        void this.#ask();
      }, TYPING_PAUSE_MS);
    } else {
      void this.#ask();
    }
    this.host.changed();
  }

  retry(): void {
    if (this.#ended) return;
    this.#outdate();
    this.#refusal = undefined;
    void this.#ask();
    this.host.changed();
  }

  async unlock(): Promise<void> {
    const context = this.#refusal?.blocked?.context;
    if (context !== undefined && (await this.host.unlock(context)))
      this.retry();
  }

  confirm(typed: string | undefined): void {
    const plan = this.#plan;
    if (!this.confirmable || !plan) return;
    this.#ended = true;
    this.host.end({ plan, typed });
  }

  cancel(): void {
    if (this.#ended) return;
    this.#outdate();
    this.#ended = true;
    this.host.end(undefined);
  }

  /** Makes what is on screen old: the plan there is dropped, as Rust holds it until then. */
  #outdate(): void {
    clearTimeout(this.#pause);
    if (!this.pending && this.#plan) this.#drop(this.#plan.id);
    this.#revision++;
  }

  #drop(plan: PlanId): void {
    this.host.backend.invoke("command_cancel", plan).catch(this.host.report);
  }

  async #ask(): Promise<void> {
    const revision = this.#revision;
    const latest = () => !this.#ended && revision === this.#revision;
    const request: ActionRequest = { ...this.asked, inputs: this.#inputs };
    let plan: Plan | undefined;
    let refusal: IpcError | undefined;
    try {
      const form = await this.host.backend.invoke(
        "extension_action_form",
        request,
      );
      if (!latest()) return;
      this.#form = form;
      if (form.ready) {
        this.host.changed();
        plan = await this.host.backend.invoke("command_plan", {
          action: "extension",
          ...request,
        });
        if (!latest()) {
          this.#drop(plan.id);
          return;
        }
      }
    } catch (error) {
      if (!latest()) return;
      refusal = toIpcError(error);
      const { blocked } = refusal;
      if (
        blocked?.reason === "unmarked" &&
        (await this.host.mark(blocked.context))
      ) {
        if (latest()) await this.#ask();
        return;
      }
      if (!latest()) return;
    }
    this.#plan = plan;
    this.#refusal = refusal;
    this.#answered = revision;
    this.host.changed();
  }
}
