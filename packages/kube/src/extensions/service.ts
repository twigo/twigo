import * as v from "valibot";
import {
  toIpcError,
  type Extension,
  type ExtensionPlace,
  type Extensions,
  type Gvr,
  type IpcError,
  type OfferedExtension,
  type Resource,
} from "@twigo/protocol";
import {
  appKey,
  Changes,
  newest,
  Watch,
  type Workbench,
} from "@twigo/workbench";
import { servedAs } from "../discovery";
import { isBuiltIn, isSectioned, kindKey, pluralTitle } from "../kinds";

/** The offered extensions whose note over a list the person opened the page from. */
const NOTED = appKey("extensions/noted", {
  version: 1,
  schema: v.array(v.string()),
  fallback: [],
});

/**
 * The extensions of the person's folder and of the store (ARCHITECTURE 5.3),
 * which the core holds and sends again at each change of them, and where the
 * installed ones place their kinds.
 */
export class UserExtensions {
  readonly changes = new Changes();
  #current: Extensions | undefined;
  #failure: IpcError | undefined;
  #unreachable: IpcError | undefined;
  #places: ReadonlyMap<string, ExtensionPlace> = new Map();
  readonly #installing = new Set<string>();

  constructor(
    private readonly workbench: Pick<Workbench, "backend" | "report" | "state">,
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

  /** Why the store could not be read, until it is asked again. */
  get unreachable(): IpcError | undefined {
    return this.#unreachable;
  }

  offered(name: string): OfferedExtension | undefined {
    return this.#current?.offered?.find((one) => one.name === name);
  }

  installing(name: string): boolean {
    return this.#installing.has(name);
  }

  /** Whether an installed extension describes the kind. */
  describes(gvr: Pick<Gvr, "group" | "resource">): boolean {
    const key = kindKey(gvr);
    return (this.#current?.installed ?? []).some(
      ({ file }) =>
        file.state === "used" &&
        file.kinds.some((kind) => kindKey(kind) === key),
    );
  }

  /**
   * What the store offers for a custom kind that nothing installed describes
   * and the person was not told of.
   */
  offerFor(gvr: Pick<Gvr, "group" | "resource">): OfferedExtension | undefined {
    if (isBuiltIn(gvr) || this.describes(gvr)) return undefined;
    const set = this.#current;
    const key = kindKey(gvr);
    const noted = this.workbench.state.get(null, NOTED);
    return set?.offered?.find(
      ({ name, about }) =>
        about.kinds.some((kind) => kindKey(kind) === key) &&
        !noted.includes(name) &&
        !set.installed.some((mine) => mine.name === name),
    );
  }

  /** Notes the extension no more, as the person opened the page from its note. */
  follow(name: string): void {
    const noted = this.workbench.state.get(null, NOTED);
    this.workbench.state.set(null, NOTED, [...noted, name]);
    this.changes.emit();
  }

  /**
   * The rows the extensions give, by `kindKey`, in the order of the
   * extensions and of their kinds, the first of a kind counting.
   */
  get places(): ReadonlyMap<string, ExtensionPlace> {
    return this.#places;
  }

  /** What a kind is called: as its row where an extension places it, else by its plural. */
  title(gvr: Pick<Gvr, "group" | "resource">, kind: string): string {
    return (
      this.#places.get(kindKey(gvr))?.title ?? pluralTitle(kind, gvr.resource)
    );
  }

  /**
   * What a list is called of which only the address is at hand: `otherwise`
   * until the cluster has said the kind and the core the set.
   */
  listTitle(gvr: Gvr, served: readonly Resource[], otherwise: string): string {
    const resource = this.#current && servedAs(served, gvr);
    return resource
      ? this.title(resource.gvr, resource.kind)
      : (this.#places.get(kindKey(gvr))?.title ?? otherwise);
  }

  /**
   * Has the core read the store, which it does at most once an hour; what the
   * store offers comes with the set.
   */
  refresh(): void {
    if (this.#unreachable) {
      this.#unreachable = undefined;
      this.changes.emit();
    }
    this.workbench.backend
      .invoke("extensions_refresh", null)
      .catch((error: unknown) => {
        this.#unreachable = toIpcError(error);
        this.changes.emit();
      });
  }

  /** Installs what the store offers as `name`, in place of the one it installed before. */
  install(name: string): void {
    this.#installing.add(name);
    this.changes.emit();
    this.workbench.backend
      .invoke("extension_install", name)
      .catch((error: unknown) => {
        this.workbench.report(error);
      })
      .finally(() => {
        this.#installing.delete(name);
        this.changes.emit();
      });
  }

  /** Removes what the store installed as `name`. */
  remove(name: string): void {
    this.workbench.backend
      .invoke("extension_remove", name)
      .catch((error: unknown) => {
        this.workbench.report(error);
      });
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
        take({ folder: "", installed: [], offered: null }, toIpcError(error));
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
