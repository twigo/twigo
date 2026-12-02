import type {
  Backend,
  Catalog as Listed,
  CatalogFailure,
  Context,
} from "@twigo/protocol";
import { Changes } from "../changes";
import { newest, Watch } from "../watch";

/** The contexts the backend's catalog lists, and the kubeconfig files it could not read, following its changes (ARCHITECTURE 5.5). */
export class Catalog {
  readonly changes = new Changes();
  #contexts: readonly Context[] | undefined;
  #failures: readonly CatalogFailure[] = [];

  /** `announce` is told of each file that fails and did not before, `recovered` of each that fails no more. */
  constructor(
    private readonly backend: Backend,
    private readonly announce: (failure: CatalogFailure) => void = () =>
      undefined,
    private readonly recovered: (source: string) => void = () => undefined,
  ) {}

  /** Undefined until the catalog's sources have been read. */
  get list(): readonly Context[] | undefined {
    return this.#contexts;
  }

  /** The files that exist and could not be read or merged, whose contexts are missing. */
  get failures(): readonly CatalogFailure[] {
    return this.#failures;
  }

  find(name: string): Context | undefined {
    return this.#contexts?.find((context) => context.name === name);
  }

  async watch(): Promise<void> {
    const watch = new Watch<Listed>(
      (on) => this.backend.subscribe("contexts_watch", null, on),
      (next) => {
        this.#set(next);
      },
    );
    this.#set(newest(await watch.start()));
  }

  #set({ contexts, failures }: Listed): void {
    const before = new Set(this.#failures.map(({ source }) => source));
    const now = new Set(failures.map(({ source }) => source));
    this.#contexts = contexts;
    this.#failures = failures;
    this.changes.emit();
    for (const failure of failures) {
      if (!before.has(failure.source)) this.announce(failure);
    }
    for (const source of before) {
      if (!now.has(source)) this.recovered(source);
    }
  }
}
