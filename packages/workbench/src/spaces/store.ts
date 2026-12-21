import type { SerializedDockview } from "dockview-react";
import * as v from "valibot";
import type { Backend, Space } from "@twigo/protocol";
import { Changes } from "../changes";
import type { ContextKeys } from "../contextkey/service";
import type { RecentEditor } from "../editors/recent";
import {
  appKey,
  spaceKey,
  type Declaration,
  type SpaceKey,
} from "../state/keys";
import type { StateStore } from "../state/store";
import type { Location } from "../views/registry";
import type { Catalog } from "./catalog";
import { LAYOUT } from "./layout";

export interface SideBarState {
  readonly visible: boolean;
  /** The container shown, once the user picked one. */
  readonly container?: string | undefined;
}

export interface PanelState {
  readonly visible: boolean;
  /** Over the editor area, which it hides, as VS Code's maximized panel. */
  readonly maximized: boolean;
}

export interface PartStates {
  readonly sidebar: SideBarState;
  readonly panel: PanelState;
  readonly secondary: SideBarState;
}

/** What a space remembers (ARCHITECTURE 4.1, 4.2); part sizes are the app's ({@link PartSizes}). */
export interface SpaceState {
  readonly editors: SerializedDockview | undefined;
  /** The panel's own editors, its logs tabs. */
  readonly panelEditors: SerializedDockview | undefined;
  readonly parts: PartStates;
  /** Views the user moved, by view ID: the container they now live in. */
  readonly placement: Readonly<Record<string, string>>;
  /** Empty for every namespace; a space that has kept none starts on its first context's own. */
  readonly namespaces: readonly string[];
  /** The editors it opened, newest first ({@link RecentEditors}). */
  readonly recent: readonly RecentEditor[];
}

export const DEFAULT_STATE: SpaceState = {
  editors: undefined,
  panelEditors: undefined,
  parts: {
    sidebar: { visible: true, container: undefined },
    panel: { visible: false, maximized: false },
    secondary: { visible: false, container: undefined },
  },
  placement: {},
  namespaces: [],
  recent: [],
};

const sideBar = (fallback: SideBarState) =>
  v.fallback(
    v.object({
      visible: v.fallback(v.boolean(), fallback.visible),
      // Optional, not undefinedable: JSON drops an undefined container, and
      // `v.object` rejects a missing key unless its schema is optional.
      container: v.fallback(v.optional(v.string()), undefined),
    }),
    fallback,
  );

/** Each key of a space's state; what does not fit falls back to the default. */
const KEYS: {
  readonly [K in keyof SpaceState]: SpaceKey<SpaceState[K]>;
} = {
  editors: spaceKey("editors", {
    version: 1,
    schema: LAYOUT,
    fallback: DEFAULT_STATE.editors,
  }),
  panelEditors: spaceKey("panelEditors", {
    version: 1,
    schema: LAYOUT,
    fallback: DEFAULT_STATE.panelEditors,
  }),
  parts: spaceKey("parts", {
    version: 1,
    schema: v.object({
      sidebar: sideBar(DEFAULT_STATE.parts.sidebar),
      panel: v.fallback(
        v.object({
          visible: v.fallback(v.boolean(), DEFAULT_STATE.parts.panel.visible),
          maximized: v.fallback(
            v.boolean(),
            DEFAULT_STATE.parts.panel.maximized,
          ),
        }),
        DEFAULT_STATE.parts.panel,
      ),
      secondary: sideBar(DEFAULT_STATE.parts.secondary),
    }),
    fallback: DEFAULT_STATE.parts,
  }),
  placement: spaceKey("placement", {
    version: 1,
    schema: v.record(v.string(), v.string()),
    fallback: DEFAULT_STATE.placement,
  }),
  namespaces: spaceKey("namespaces", {
    version: 1,
    schema: v.array(v.string()),
    fallback: DEFAULT_STATE.namespaces,
  }),
  recent: spaceKey("recent", {
    version: 1,
    schema: v.array(v.object({ uri: v.string(), title: v.string() })),
    fallback: DEFAULT_STATE.recent,
  }),
};

const STATE_KEYS = Object.keys(KEYS) as (keyof SpaceState)[];

const ACTIVE = appKey<string | undefined>("spaces/active", {
  version: 1,
  schema: v.string(),
  fallback: undefined,
});

export function viewKey<T>(
  view: string,
  declaration: Declaration<T>,
): SpaceKey<T> {
  return spaceKey(`view/${view}`, declaration);
}

/**
 * The spaces of the window and the state of each. Switching spaces moves
 * the whole workbench. The side bar shows the spaces whose contexts the catalog
 * lists; the others keep their state until their contexts come back.
 */
export class Spaces {
  readonly changes = new Changes();
  /** Undefined until loaded. */
  #all: readonly Space[] | undefined;
  #active: string | undefined;
  #opening = false;
  readonly #states = new Map<string, SpaceState>();
  readonly #closed = new Set<(id: string) => void>();
  /** The spaces whose scope no one has chosen, which follow what their context names. */
  readonly #unscoped = new Set<string>();

  constructor(
    private readonly backend: Backend,
    private readonly store: StateStore,
    private readonly catalog: Catalog,
    private readonly keys: ContextKeys,
    private readonly onError: (error: unknown) => void,
  ) {
    catalog.changes.subscribe(() => {
      if (!this.#all) return;
      for (const id of this.#unscoped) {
        const state = this.#states.get(id);
        const start = this.#startsOn(id);
        if (state && state.namespaces.join() !== start.join()) {
          this.#states.set(id, { ...state, namespaces: start });
        }
      }
      this.#refresh();
    });
  }

  /** The spaces the side bar shows; every saved one until the catalog is read. */
  get list(): readonly Space[] {
    return (this.#all ?? []).filter(
      (space) => this.lacking(space) === undefined,
    );
  }

  /** The first context of `space` that the catalog does not list, which keeps the side bar from showing the space; none until the catalog is read. */
  lacking(space: Space): string | undefined {
    if (this.catalog.list === undefined) return undefined;
    return space.contexts.find((name) => !this.catalog.find(name));
  }

  get active(): Space | undefined {
    return this.list.find((space) => space.id === this.#active);
  }

  get(id: string): Space | undefined {
    return this.list.find((space) => space.id === id);
  }

  /** The space that stands for a context: its own space of one context, else the first that lists it. */
  ofContext(context: string): Space | undefined {
    return (
      this.list.find(
        ({ contexts }) => contexts.length === 1 && contexts[0] === context,
      ) ?? this.list.find(({ contexts }) => contexts.includes(context))
    );
  }

  /** Reads the spaces, then selects the one active when the app last ran, else the first. */
  async load(): Promise<void> {
    this.#all = await this.backend.invoke("spaces_list", null);
    this.#active = this.store.get(null, ACTIVE);
    this.#refresh();
  }

  select(id: string): void {
    const space = this.list.find((candidate) => candidate.id === id);
    if (!space) throw new Error(`no space ${id}`);
    this.#active = id;
    this.store.set(null, ACTIVE, id);
    this.#setKeys(space);
    this.changes.emit();
  }

  /** The one-context space of a context, created if needed, becomes active. */
  async open(context: string): Promise<Space> {
    const space = await this.backend.invoke("space_open", context);
    this.show(space);
    return space;
  }

  show(space: Space): void {
    this.add(space);
    this.select(space.id);
  }

  /** A space the core opened joins the side bar; the active one stays. */
  add(space: Space): void {
    // Another open of the same context may have added the space meanwhile.
    const all = this.#all ?? [];
    if (all.some((candidate) => candidate.id === space.id)) return;
    this.#all = [...all, space];
    this.keys.set("space.count", this.list.length);
    this.changes.emit();
  }

  /**
   * Takes a space off the list, which keeps what it remembers for when its
   * context is opened again. One beside it takes the place of an active one.
   */
  async close(id: string): Promise<void> {
    await this.backend.invoke("space_close", id);
    const at = this.list.findIndex((space) => space.id === id);
    this.#all = (this.#all ?? []).filter((space) => space.id !== id);
    const next = this.list[at] ?? this.list[at - 1];
    if (id === this.#active && next) this.select(next.id);
    this.#refresh();
    for (const closed of this.#closed) closed(id);
  }

  /** Tells `listener` the id of each space that {@link close} took off the list, whose sessions end with it. */
  onClose(listener: (id: string) => void): () => void {
    this.#closed.add(listener);
    return () => {
      this.#closed.delete(listener);
    };
  }

  state(id: string): SpaceState {
    let state = this.#states.get(id);
    if (!state) {
      const read = <K extends keyof SpaceState>(key: K) =>
        this.store.get(id, KEYS[key]);
      const layout = (key: "editors" | "panelEditors") => {
        if (this.store.unreadable(id, KEYS[key])) {
          this.backend
            .invoke("diagnostics_log", {
              level: "warn",
              message: `left out a saved layout that does not read (${key})`,
              stack: null,
              source: "layout",
            })
            .catch(() => undefined);
        }
        return read(key);
      };
      const chosen = this.store.has(id, KEYS.namespaces);
      if (!chosen) this.#unscoped.add(id);
      state = {
        editors: layout("editors"),
        panelEditors: layout("panelEditors"),
        parts: read("parts"),
        placement: read("placement"),
        namespaces: chosen ? read("namespaces") : this.#startsOn(id),
        recent: read("recent"),
      };
      this.#states.set(id, state);
    }
    return state;
  }

  update(id: string, change: (state: SpaceState) => SpaceState): void {
    const before = this.state(id);
    const after = change(before);
    if (after === before) return;
    if (after.namespaces !== before.namespaces) this.#unscoped.delete(id);
    this.#states.set(id, after);
    for (const key of STATE_KEYS) {
      if (after[key] !== before[key]) this.store.set(id, KEYS[key], after[key]);
    }
    this.changes.emit();
  }

  setPart<L extends Location>(
    id: string,
    location: L,
    part: Partial<PartStates[L]>,
  ): void {
    this.update(id, (state) => {
      const current = state.parts[location];
      const next = { ...current, ...part };
      const keys = Object.keys(next) as (keyof PartStates[L])[];
      if (keys.every((key) => next[key] === current[key])) return state;
      return { ...state, parts: { ...state.parts, [location]: next } };
    });
  }

  /** The namespace the space's first context names, as kubectl and k9s start on it, else every namespace. */
  #startsOn(id: string): readonly string[] {
    const context = this.#all?.find((space) => space.id === id)?.contexts[0];
    const namespace = context && this.catalog.find(context)?.namespace;
    return namespace ? [namespace] : DEFAULT_STATE.namespaces;
  }

  /** What a view keeps in a space, under the key it declared with `viewKey`. */
  view<T>(id: string, key: SpaceKey<T>): T {
    return this.store.get(id, key);
  }

  setView<T>(id: string, key: SpaceKey<T>, value: T): void {
    this.store.set(id, key, value);
    this.changes.emit();
  }

  /**
   * Keeps the selection on a space the side bar shows, and opens the first
   * context's space when the catalog lists contexts but no space has them.
   */
  #refresh(): void {
    const list = this.list;
    this.keys.set("space.count", list.length);
    const active = this.active ?? list[0];
    if (active && active.id !== this.#active) this.select(active.id);
    else this.#setKeys(active);
    this.changes.emit();
    const first = this.catalog.list?.[0];
    if (list.length === 0 && first && !this.#opening) {
      this.#opening = true;
      this.open(first.name)
        .catch(this.onError)
        .finally(() => {
          this.#opening = false;
        });
    }
  }

  #setKeys(space: Space | undefined): void {
    const contexts = space?.contexts ?? [];
    this.keys.set("space.id", space?.id);
    this.keys.set("space.contexts", contexts);
    this.keys.set("space.multiContext", contexts.length > 1);
    const only = contexts.length === 1 ? contexts[0] : undefined;
    this.keys.set("context.name", only);
    const access =
      only === undefined ? undefined : this.catalog.find(only)?.access;
    this.keys.set("context.mode", access?.mode);
    this.keys.set("context.readOnly", access?.mode === "read-only");
    this.keys.set("context.unlocked", Boolean(access?.unlockedUntil));
  }
}
