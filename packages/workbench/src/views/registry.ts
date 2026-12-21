import type { ComponentType, ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import type { ContextColor } from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import { Changes } from "../changes";
import {
  evaluate,
  parseWhen,
  type Lookup,
  type When,
} from "../contextkey/when";

/** A part that shows and hides, and keeps its size (ARCHITECTURE 4.1). */
export type Location = "sidebar" | "panel" | "secondary";

/** Where a view container sits; the panel holds inputs by URI instead (ARCHITECTURE 4.1). */
export type SideBar = Exclude<Location, "panel">;

export const SIDE_BARS: readonly SideBar[] = ["sidebar", "secondary"];

export const LOCATION_TITLES: Readonly<Record<Location, string>> = {
  sidebar: "Primary Side Bar",
  panel: "Panel",
  secondary: "Secondary Side Bar",
};

export interface ViewContainer {
  readonly id: string;
  readonly title: string;
  readonly icon: LucideIcon;
  readonly location: SideBar;
  readonly order?: number;
}

/** A view: a descriptor, so the user can move it to another container. */
export interface View {
  readonly id: string;
  readonly title: string;
  readonly container: string;
  readonly when?: string;
  readonly order?: number;
  /** Drawn for the active space, keyed by it, so a view holds nothing of the space before. */
  readonly component: ComponentType<{ readonly space: string }>;
}

export type Alignment = "left" | "right";

/**
 * One entry of the status bar, as data (ARCHITECTURE 4.1): the bar draws
 * every entry alike, so a contribution says what it shows, not how.
 */
export interface StatusEntry {
  /** Unique within its item. */
  readonly id: string;
  /** Empty for an entry that is a mark, which its tooltip then names. */
  readonly text: string;
  readonly icon?: LucideIcon;
  /** Spins the icon while work is under way. */
  readonly spin?: boolean;
  /** A dot before the text. */
  readonly tone?: Tone;
  /** The text in the quiet role: a fact more than a state. */
  readonly quiet?: boolean;
  /** The context's colour behind the entry, as the rail's tile has it. */
  readonly accent?: ContextColor;
  /** What hover shows, and the name of an entry with no text. */
  readonly tooltip?: string;
  /** A click; without one the entry only shows. */
  readonly run?: () => void;
  /** Set when `run` shows or hides something. */
  readonly expanded?: boolean;
  /** A popover the entry opens, dismissed by Escape or a click elsewhere. */
  readonly popover?: {
    readonly open: boolean;
    readonly onOpenChange: (open: boolean) => void;
    readonly content: ReactNode;
  };
  /** A panel that stays above the entry until its owner closes it. */
  readonly panel?: ReactNode;
}

export interface StatusBarItem {
  readonly id: string;
  readonly alignment: Alignment;
  /** Higher sits further out: leftmost on the left, rightmost on the right. */
  readonly priority: number;
  readonly when?: string;
  /** A hook: the entries to show now, none to show nothing. */
  readonly useEntries: () => readonly StatusEntry[];
}

/**
 * What the editor area of a space shows while no editor is open, in place
 * of the workbench's own key hints, such as a cluster's home.
 */
export interface Watermark {
  readonly id: string;
  readonly when?: string;
  readonly component: ComponentType<{ readonly space: string }>;
}

/** The numbers at the end of a place's row. */
export interface PlaceNumbers {
  /** How many stand out, above zero, in their tone: what fails, what waits, what runs. */
  readonly marked?: {
    readonly tone: Tone;
    readonly count: number;
    /** What the tone says, for who does not see it: `failing`. */
    readonly word: string;
  };
  /** How many there are. */
  readonly total?: number;
}

/** A row of the side bar that opens an editor. */
export interface Place {
  /** The editor it opens. */
  readonly uri: string;
  readonly label: string;
  /** What narrows it, quieter: `Failing`, `payments`. */
  readonly detail?: string;
  /** Its icon, or the letter that stands for what has none of its own. */
  readonly icon: LucideIcon | string;
  /** What types it in quick access, shown under the pointer: `:po`. */
  readonly hint?: string;
  readonly numbers?: PlaceNumbers;
}

/** A run of places: under a caption that folds it, or with none, by itself. */
export interface PlaceGroup {
  /** Unique in the side bar, since what a person folded is kept by it. */
  readonly id: string;
  readonly caption?: string;
  /** Whether its rows show, as {@link Folds} says; they do where no caption folds it. */
  readonly open?: boolean;
  /** How many fail in it, which its caption says while it is folded. */
  readonly failing?: number;
  /** Its places with a total of 0 wait behind `N empty`. */
  readonly foldsEmpty?: boolean;
  readonly places: readonly Place[];
  /** Groups within it, each a row that folds, before its places. */
  readonly groups?: readonly PlaceGroup[];
}

/** What one source puts in the side bar. */
export interface Places {
  readonly groups: readonly PlaceGroup[];
  /** More are on their way. */
  readonly loading?: boolean;
  /** Under the rows, such as why there are no more. */
  readonly notice?: ReactNode;
}

/** Which groups of a space are open: what the person chose, else what the group starts as. */
export interface Folds {
  isOpen(group: string, byDefault: boolean): boolean;
}

/**
 * What a feature puts in the side bar, as data (ARCHITECTURE 4.1): the
 * places of every source are one list, and what a place opens opens in the
 * editor area, so a feature that has more to go to adds a row.
 */
export interface PlaceSource {
  readonly id: string;
  /** From the top down, ascending. */
  readonly order: number;
  /** A hook: its places in the space, read while the side bar shows. */
  readonly usePlaces: (space: string, folds: Folds) => Places;
}

interface Conditional<T> {
  readonly item: T;
  readonly when: When | undefined;
}

/** The view containers, views, status-bar items and watermarks that features contribute. */
export class Views {
  readonly changes = new Changes();
  readonly #containers = new Map<string, ViewContainer>();
  readonly #views = new Map<string, Conditional<View>>();
  readonly #items = new Map<string, Conditional<StatusBarItem>>();
  readonly #watermarks = new Map<string, Conditional<Watermark>>();
  readonly #places = new Map<string, PlaceSource>();

  registerContainer(container: ViewContainer): () => void {
    return this.#add(this.#containers, container.id, container);
  }

  registerView(view: View): () => void {
    return this.#add(this.#views, view.id, conditional(view));
  }

  registerStatusBarItem(item: StatusBarItem): () => void {
    return this.#add(this.#items, item.id, conditional(item));
  }

  registerWatermark(watermark: Watermark): () => void {
    return this.#add(this.#watermarks, watermark.id, conditional(watermark));
  }

  registerPlaces(source: PlaceSource): () => void {
    return this.#add(this.#places, source.id, source);
  }

  /** The sources of the side bar's places, from the top down. */
  places(): PlaceSource[] {
    return [...this.#places.values()].sort(byOrder);
  }

  containers(location: SideBar): ViewContainer[] {
    return [...this.#containers.values()]
      .filter((container) => container.location === location)
      .sort(byOrder);
  }

  container(id: string): ViewContainer | undefined {
    return this.#containers.get(id);
  }

  view(id: string): View | undefined {
    return this.#views.get(id)?.item;
  }

  allViews(): View[] {
    return [...this.#views.values()].map(({ item }) => item);
  }

  /** Every `when` of a view, a status-bar item or a watermark. */
  whens(): string[] {
    return [
      ...this.#views.values(),
      ...this.#items.values(),
      ...this.#watermarks.values(),
    ].flatMap(({ item }) => (item.when === undefined ? [] : [item.when]));
  }

  /**
   * The views shown in a container: those placed there by the user, else by
   * their descriptor, whose `when` holds.
   */
  viewsIn(
    container: string,
    placement: Readonly<Record<string, string>>,
    lookup: Lookup,
  ): View[] {
    return [...this.#views.values()]
      .filter(
        ({ item }) => (placement[item.id] ?? item.container) === container,
      )
      .filter(({ when }) => !when || evaluate(when, lookup))
      .map(({ item }) => item)
      .sort(byOrder);
  }

  statusBarItems(alignment: Alignment, lookup: Lookup): StatusBarItem[] {
    return [...this.#items.values()]
      .filter(({ item }) => item.alignment === alignment)
      .filter(({ when }) => !when || evaluate(when, lookup))
      .map(({ item }) => item)
      .sort((a, b) =>
        alignment === "left"
          ? b.priority - a.priority
          : a.priority - b.priority,
      );
  }

  /** The first registered watermark whose `when` holds. */
  watermark(lookup: Lookup): Watermark | undefined {
    for (const { item, when } of this.#watermarks.values()) {
      if (!when || evaluate(when, lookup)) return item;
    }
    return undefined;
  }

  #add<T>(map: Map<string, T>, id: string, value: T): () => void {
    if (map.has(id)) throw new Error(`${id} is already registered`);
    map.set(id, value);
    this.changes.emit();
    return () => {
      if (map.get(id) !== value) return;
      map.delete(id);
      this.changes.emit();
    };
  }
}

function conditional<T extends { readonly when?: string }>(
  item: T,
): Conditional<T> {
  return {
    item,
    when: item.when === undefined ? undefined : parseWhen(item.when),
  };
}

function byOrder(
  a: { readonly order?: number },
  b: { readonly order?: number },
) {
  return (a.order ?? 0) - (b.order ?? 0);
}
