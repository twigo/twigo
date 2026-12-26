import {
  toIpcError,
  type Extension,
  type ExtensionPlace,
  type Extensions,
  type Gvr,
  type IpcError,
  type Resource,
} from "@twigo/protocol";
import { Changes, newest, Watch, type Workbench } from "@twigo/workbench";
import { servedAs } from "../discovery";
import { isSectioned, kindKey, pluralTitle } from "../kinds";

/**
 * The extensions of the person's folder (ARCHITECTURE 5.3), which the core
 * reads and sends again at each change of their files, and where they place
 * their kinds.
 */
export class UserExtensions {
  readonly changes = new Changes();
  #current: Extensions | undefined;
  #failure: IpcError | undefined;
  #places: ReadonlyMap<string, ExtensionPlace> = new Map();

  constructor(
    private readonly workbench: Pick<Workbench, "backend" | "report">,
  ) {
    void this.#watch();
  }

  /** The set, none until the core has answered. */
  get current(): Extensions | undefined {
    return this.#current;
  }

  /** Why the set is empty, where the core could not say it. */
  get failure(): IpcError | undefined {
    return this.#failure;
  }

  /**
   * The rows the extensions give, by `kindKey`, in the order of the
   * extensions and of their kinds, the first of a kind counting.
   */
  get places(): ReadonlyMap<string, ExtensionPlace> {
    return this.#places;
  }

  place(gvr: Pick<Gvr, "group" | "resource">): ExtensionPlace | undefined {
    return this.#places.get(kindKey(gvr));
  }

  /** What a kind is called: as its row where an extension places it, else by its plural. */
  title(gvr: Pick<Gvr, "group" | "resource">, kind: string): string {
    return this.place(gvr)?.title ?? pluralTitle(kind, gvr.resource);
  }

  /**
   * What a list is called of which only the address is at hand: `otherwise`
   * until the cluster has said the kind and the core the set.
   */
  listTitle(gvr: Gvr, served: readonly Resource[], otherwise: string): string {
    const resource = this.#current && servedAs(served, gvr);
    return resource
      ? this.title(resource.gvr, resource.kind)
      : (this.place(gvr)?.title ?? otherwise);
  }

  /** Shows an extension's folder, or with none the folder that holds them all. */
  reveal(name: string | null): void {
    this.workbench.backend
      .invoke("extensions_reveal", name)
      .catch((error: unknown) => {
        this.workbench.report(error);
      });
  }

  async #watch(): Promise<void> {
    const take = (next: Extensions, failure?: IpcError) => {
      this.#current = next;
      this.#failure = failure;
      this.#places = placesOf(next.installed);
      this.changes.emit();
    };
    const watch = new Watch<Extensions>(
      (on) => this.workbench.backend.subscribe("extensions_watch", null, on),
      take,
    );
    try {
      take(newest(await watch.start()));
    } catch (error) {
      this.workbench.report(error);
      // Nothing waits for a set that may not come.
      if (!this.#current)
        take({ folder: "", installed: [] }, toIpcError(error));
    }
  }
}

function placesOf(
  installed: readonly Extension[],
): ReadonlyMap<string, ExtensionPlace> {
  const places = new Map<string, ExtensionPlace>();
  for (const { file } of installed) {
    if (file.state !== "used") continue;
    for (const { group, resource, place } of file.kinds) {
      const gvr = { group, resource };
      const key = kindKey(gvr);
      if (place && !places.has(key) && !isSectioned(gvr))
        places.set(key, place);
    }
  }
  return places;
}
