import type { Backend } from "@twigo/protocol";
import type { ErrorLike } from "../errors";
import { newest, Watch } from "../watch";

/**
 * What Twigo's own files could not do, as Rust lists it (ARCHITECTURE 4.10):
 * the list is the run's and changes as a report of a code replaces its last.
 */
export class Problems {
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
        this.#set(next);
      },
    );
    this.#set(newest(await watch.start()));
  }

  #set(list: readonly ErrorLike[]): void {
    const before = new Set(this.#list.map(({ code }) => code));
    const now = new Set(list.map(({ code }) => code));
    this.#list = list;
    for (const problem of list) {
      if (!before.has(problem.code)) this.announce(problem);
    }
    for (const code of before) {
      if (!now.has(code)) this.cleared(code);
    }
  }
}
