import type { Backend } from "@twigo/protocol";
import type { ErrorLike } from "../errors";
import { newest, Watch } from "../watch";

/**
 * What Twigo's own files could not do (ARCHITECTURE 4.10): as Rust lists it,
 * which changes as a report of a code replaces its last, and as the webview
 * finds it in what only it can read, each source's list as a whole.
 */
export class Problems {
  #remote: readonly ErrorLike[] = [];
  readonly #local = new Map<string, readonly ErrorLike[]>();
  #list: readonly ErrorLike[] = [];

  /** `announce` is told of each problem whose code the list did not hold before, `cleared` of each code it holds no more, so a problem that returns is told again. */
  constructor(
    private readonly backend: Backend,
    private readonly announce: (problem: ErrorLike) => void,
    private readonly cleared: (code: string) => void,
  ) {}

  get list(): readonly ErrorLike[] {
    return this.#list;
  }

  async watch(): Promise<void> {
    const watch = new Watch<readonly ErrorLike[]>(
      (on) => this.backend.subscribe("problems_watch", null, on),
      (next) => {
        this.#remote = next;
        this.#update();
      },
    );
    this.#remote = newest(await watch.start());
    this.#update();
  }

  /** Replaces what the webview's source of this name found with `list`. */
  setLocal(source: string, list: readonly ErrorLike[]): void {
    this.#local.set(source, list);
    this.#update();
  }

  #update(): void {
    const before = new Set(this.#list.map(({ code }) => code));
    const list = [this.#remote, ...this.#local.values()].flat();
    const now = new Set<string>();
    this.#list = list;
    for (const problem of list) {
      if (now.has(problem.code)) continue;
      now.add(problem.code);
      if (!before.has(problem.code)) this.announce(problem);
    }
    for (const code of before) {
      if (!now.has(code)) this.cleared(code);
    }
  }
}
