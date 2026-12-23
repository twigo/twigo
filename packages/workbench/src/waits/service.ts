import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import { Changes } from "../changes";

/**
 * One thing that waits for the person or runs on wherever they look, such as
 * an agent's ask, a sign-in or a deletion, as data (ARCHITECTURE 4.1): the
 * side bar's foot, or while it is hidden the end of the window's top row, says
 * it for as long as it does.
 */
export interface Wait {
  /** Unique among all that waits. */
  readonly id: string;
  readonly icon: LucideIcon;
  /** Spins the icon while work is under way. */
  readonly spin?: boolean;
  readonly text: string;
  /** What hover says beyond the text. */
  readonly tooltip?: string;
  readonly action?: WaitAction;
  /** What its row in the menu shows in place of its text and its action: all there is to read, and what to do. */
  readonly content?: ReactNode;
}

/** What there is to do about a thing that waits: its button in the menu, and a click on it where it waits alone. */
export interface WaitAction {
  readonly label: string;
  readonly run: () => void;
  /** Set when `run` shows or hides something. */
  readonly expanded?: boolean;
  /** It ends something, so only its button runs it: a click on the words opens the menu. */
  readonly ends?: boolean;
}

export interface WaitSource {
  /** From the top down, ascending: the first that waits is the one its button has words for. */
  readonly order: number;
  /** What moves when `waits` may answer otherwise. */
  readonly changes: readonly Changes[];
  readonly waits: () => readonly Wait[];
}

/** What a source said last. */
interface Said {
  readonly order: number;
  waits: readonly Wait[];
}

/** Whether a click opens the menu: there is more to read or to choose from than the button's words and one action. */
export function opensMenu([first, second]: readonly Wait[]): boolean {
  return (
    second !== undefined ||
    first?.content !== undefined ||
    first?.action?.ends === true
  );
}

/**
 * What waits, of every source, and whether its menu is open. The menu closes
 * once there is nothing to open it for, so that what comes next does not come
 * with a menu nobody asked for. A source that throws says nothing until it
 * changes, and takes no other with it.
 */
export class Waits {
  readonly changes = new Changes();
  readonly #said: Said[] = [];
  #open = false;

  constructor(private readonly onError: (error: unknown) => void) {}

  register({ order, changes, waits }: WaitSource): void {
    const said: Said = { order, waits: [] };
    const read = () => {
      try {
        said.waits = waits();
      } catch (error) {
        said.waits = [];
        this.onError(error);
      }
    };
    read();
    this.#said.push(said);
    this.#said.sort((a, b) => a.order - b.order);
    for (const each of changes) {
      each.subscribe(() => {
        read();
        if (this.#open && !opensMenu(this.list)) this.#open = false;
        this.changes.emit();
      });
    }
  }

  get list(): readonly Wait[] {
    return this.#said.flatMap(({ waits }) => waits);
  }

  get open(): boolean {
    return this.#open;
  }

  show(open: boolean): void {
    if (open === this.#open) return;
    this.#open = open;
    this.changes.emit();
  }
}
