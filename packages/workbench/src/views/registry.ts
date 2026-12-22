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
  /** The context's colour behind the entry, as the side bar's swatch has it. */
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
  /** Set while they are of the scope before, until their own come: they dim where those are late, and keep no row in place. */
  readonly stale?: boolean;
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
  /** What its caption says of it while it is folded, such as how many fail. */
  readonly numbers?: PlaceNumbers;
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
  /** A hook: its places in the space, read while the side bar shows, and mounted anew for another space. */
  readonly usePlaces: (space: string, folds: Folds) => Places;
}

interface Conditional<T> {
  readonly item: T;
  readonly when: When | undefined;
}

/** The status-bar items, watermarks and places that features contribute. */
export class Views {
  readonly changes = new Changes();
  readonly #items = new Map<string, Conditional<StatusBarItem>>();
  readonly #watermarks = new Map<string, Conditional<Watermark>>();
  readonly #places = new Map<string, PlaceSource>();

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
    return [...this.#places.values()].sort((a, b) => a.order - b.order);
  }

  /** Every `when` of a status-bar item or a watermark. */
  whens(): string[] {
    return [...this.#items.values(), ...this.#watermarks.values()].flatMap(
      ({ item }) => (item.when === undefined ? [] : [item.when]),
    );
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
