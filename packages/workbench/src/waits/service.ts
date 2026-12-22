import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import { Changes } from "../changes";

/**
 * One thing that waits for the person or runs on wherever they look, such as
 * an agent's ask, a sign-in or a deletion, as data (ARCHITECTURE 4.1): the
 * title bar's right end says it for as long as it does.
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
  /** From the top down, ascending: the first that waits is the one the title bar has words for. */
  readonly order: number;
  /** What moves when `waits` may answer otherwise. */
  readonly changes: readonly Changes[];
  readonly waits: () => readonly Wait[];
}

/** Whether a click opens the menu: there is more to read or to choose from than the title bar's words and one action. */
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
 * with a menu nobody asked for.
 */
export class Waits {
  readonly changes = new Changes();
  readonly #sources: WaitSource[] = [];
  #open = false;

  register(source: WaitSource): void {
    this.#sources.push(source);
    this.#sources.sort((a, b) => a.order - b.order);
    for (const changes of source.changes) {
      changes.subscribe(() => {
        if (this.#open && !opensMenu(this.list)) this.#open = false;
        this.changes.emit();
      });
    }
  }

  get list(): readonly Wait[] {
    return this.#sources.flatMap((source) => source.waits());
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
