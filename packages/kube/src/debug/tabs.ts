import {
  toIpcError,
  type DebugContainers,
  type DebugRights,
  type DebugSession,
  type IpcError,
  type ShellEnd,
} from "@twigo/protocol";
import type { SessionState } from "@twigo/workbench";
import type { DebugInput } from "../uri";
import { ShellTabs } from "../xterm/tabs";
import {
  ShellTerminal,
  type SessionStart,
  type TerminalOptions,
} from "../xterm/terminal";
import type { Ending } from "../xterm/words";
import { beside, debugEnding, refusal } from "./words";

export interface DebugChoice {
  /** The container it looks into: none until the person names one or the pod's are read. */
  readonly container: string | undefined;
  readonly image: string;
  readonly rights: DebugRights;
}

export type DebugStart = SessionStart & { readonly debug: DebugSession };

export type Found =
  | ({ readonly state: "ready" } & DebugContainers)
  | { readonly state: "failed"; readonly error: IpcError };

/** What the debug tabs keep between them: the image a space's last debug container ran. */
export interface Images {
  last(space: string): string;
  ran(space: string, image: string): void;
}

/**
 * One debug tab (ARCHITECTURE 4.6): the form that asks what to add, while
 * nothing runs, and the terminal of the container it added, in the same
 * place. A start that opened no shell goes back to the form with the reason.
 */
export class DebugTab extends ShellTerminal {
  readonly #options: TerminalOptions;
  readonly #changed: () => void;
  readonly #images: Images;
  #choice: DebugChoice;
  #found: Found | undefined;
  #reading = false;
  #planning = false;
  #refusal: Ending | undefined;
  #debug: DebugSession | undefined;

  constructor(
    readonly input: DebugInput,
    options: TerminalOptions,
    images: Images,
    changed: () => void,
    session: DebugStart | undefined,
  ) {
    super(options, changed, session);
    this.#options = options;
    this.#changed = changed;
    this.#images = images;
    this.#debug = session?.debug;
    this.#choice = {
      container: undefined,
      image: images.last(input.space),
      rights: "same",
    };
  }

  /** Whether the tab shows its form: no session of its own is under way or has run. */
  get asks(): boolean {
    return this.getStatus().state === "restored";
  }

  /** The choice, the container the pod names until the person names one. */
  get choice(): DebugChoice {
    const { container, ...rest } = this.#choice;
    const found = this.#found?.state === "ready" ? this.#found : undefined;
    const known =
      found === undefined ||
      found.containers.some(({ name }) => name === container);
    return {
      ...rest,
      container: known && container !== undefined ? container : found?.default,
    };
  }

  get found(): Found | undefined {
    return this.#found;
  }

  get planning(): boolean {
    return this.#planning;
  }

  get refusal(): Ending | undefined {
    return this.#refusal;
  }

  get debug(): DebugSession | undefined {
    return this.#debug;
  }

  choose(choice: Partial<DebugChoice>): void {
    this.#choice = { ...this.#choice, ...choice };
    this.#changed();
  }

  setPlanning(planning: boolean): void {
    this.#planning = planning;
    this.#changed();
  }

  /** Reads the pod's containers anew: which of them stay up changes. */
  async read(): Promise<void> {
    if (this.#reading) return;
    this.#reading = true;
    const { space, namespace, pod } = this.input;
    try {
      const found = await this.#options.backend.invoke("debug_containers", {
        space,
        namespace,
        pod,
      });
      this.#found = { state: "ready", ...found };
    } catch (error) {
      this.#found = { state: "failed", error: toIpcError(error) };
    } finally {
      this.#reading = false;
    }
    this.#changed();
  }

  override start(session: DebugStart): void {
    this.#debug = session.debug;
    this.#refusal = undefined;
    super.start(session);
  }

  protected override running(): void {
    const { container, image, rights } = this.choice;
    this.#images.ran(this.input.space, image);
    if (this.#debug && container !== undefined) {
      this.say([beside(container, this.#debug, rights)]);
    }
  }

  protected override ended(end: ShellEnd, ran: boolean): void {
    if (ran) {
      this.sayEnding(debugEnding(end));
      return;
    }
    this.#refusal = refusal(end, this.choice.image);
    this.stop();
  }
}

export class DebugTabs extends ShellTabs<DebugInput, DebugStart, DebugTab> {
  constructor(options: TerminalOptions, images: Images) {
    super(
      (input, changed, session) =>
        new DebugTab(input, options, images, changed, session),
    );
  }

  /** A form is no session, so its tab says nothing of one. */
  override state(uri: string): SessionState | undefined {
    return this.get(uri)?.asks === false ? super.state(uri) : undefined;
  }
}
