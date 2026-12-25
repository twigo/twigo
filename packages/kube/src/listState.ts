import type { Sort, TextRefusal } from "@twigo/protocol";
import { Changes } from "@twigo/workbench";
import type { Health } from "./columns";
import type { ObjectTab } from "./object/tabs";
import type { ListInput } from "./uri";

interface State {
  readonly sort?: Sort | undefined;
  readonly text?: string;
  /** What Rust refused of the text: while the field holds it, the list asks with the text it kept. */
  readonly refusal?: TextRefusal | undefined;
  /** Null when the user showed every row over the health in the URI. */
  readonly health?: Health | null;
  /** The groups the person opened or closed, the other way round from how they start. */
  readonly toggled: ReadonlySet<string>;
  /** The filter field was asked to take the focus and has not yet. */
  readonly focus: boolean;
  /** The view the row's details show, kept as the selection moves. */
  readonly details: ObjectTab;
  /** The width the details beside the list take from it, in px; 0 without them. */
  readonly inspector: number;
  /** The width the list keeps for its group's strip, in px; 0 until the strip's actions have shown their last stage. */
  readonly stripMin: number;
  /** By health, and `all`, the most characters its count had while the text was empty. */
  readonly countDigits: Readonly<Record<string, number>>;
}

const INITIAL: State = {
  toggled: new Set(),
  focus: false,
  details: "overview",
  inspector: 0,
  stripMin: 0,
  countDigits: {},
};

/**
 * What each open list editor shows, by URI (ARCHITECTURE 4.4): its sort,
 * its text filter, its picked health, its toggled groups, the asks for
 * its filter field's focus and the view its details show, so an editor that
 * mounts again shows the same. A list that closes opens again with the text
 * and health of its URI (4.4). The room its details take from it is 0 once
 * the editor unmounts, and the width its strip needs stays as its actions
 * last measured it, as does the room its health counts keep.
 */
export class ListStates {
  readonly changes = new Changes();
  /** The strip's measures, which only the strip and a list beside its details read. */
  readonly strip = new Changes();
  readonly #lists = new Map<string, State>();

  #get(uri: string): State {
    return this.#lists.get(uri) ?? INITIAL;
  }

  #update(uri: string, change: Partial<State>): void {
    this.#lists.set(uri, { ...this.#get(uri), ...change });
    this.changes.emit();
  }

  #measure(uri: string, change: Partial<State>): void {
    this.#lists.set(uri, { ...this.#get(uri), ...change });
    this.strip.emit();
  }

  /** Undefined is the list's own order. */
  sort(uri: string): Sort | undefined {
    return this.#get(uri).sort;
  }

  setSort(uri: string, sort: Sort | undefined): void {
    this.#update(uri, { sort });
  }

  setText(uri: string, text: string): void {
    this.#update(uri, { text, refusal: undefined });
  }

  refuseText(uri: string, refusal: TextRefusal): void {
    this.#update(uri, { refusal });
  }

  /**
   * What the list of `input` is filtered by: the text in its field and, while
   * Rust refuses that one, why; the text its rows answer, which a refused one
   * leaves as it was; and the health it keeps to, none for every row.
   */
  asked(uri: string, input: ListInput) {
    const state = this.#get(uri);
    const typed = state.text ?? input.text ?? "";
    const refusal = state.refusal?.text === typed ? state.refusal : undefined;
    const health =
      state.health === null ? undefined : (state.health ?? input.health);
    return { typed, text: refusal?.kept ?? typed, health, refusal };
  }

  /** Null shows every row, whatever health the list's URI names. */
  setHealth(uri: string, health: Health | null): void {
    if (this.#get(uri).health !== health) this.#update(uri, { health });
  }

  toggled(uri: string): ReadonlySet<string> {
    return this.#get(uri).toggled;
  }

  toggleGroup(uri: string, value: string): void {
    const toggled = new Set(this.#get(uri).toggled);
    if (!toggled.delete(value)) toggled.add(value);
    this.#update(uri, { toggled });
  }

  /** Opens a workload, whose group starts closed. */
  openWorkload(uri: string, group: string): void {
    if (!this.#get(uri).toggled.has(group)) this.toggleGroup(uri, group);
  }

  /** These workloads are open and every other is closed. */
  openOnly(uri: string, groups: Iterable<string>): void {
    this.#update(uri, { toggled: new Set(groups) });
  }

  detailsTab(uri: string): ObjectTab {
    return this.#get(uri).details;
  }

  setDetailsTab(uri: string, details: ObjectTab): void {
    if (this.#get(uri).details !== details) this.#update(uri, { details });
  }

  inspector(uri: string): number {
    return this.#get(uri).inspector;
  }

  setInspector(uri: string, inspector: number): void {
    if (this.#get(uri).inspector !== inspector)
      this.#measure(uri, { inspector });
  }

  stripMin(uri: string): number {
    return this.#get(uri).stripMin;
  }

  setStripMin(uri: string, stripMin: number): void {
    if (this.#get(uri).stripMin !== stripMin) this.#measure(uri, { stripMin });
  }

  countDigits(uri: string): Readonly<Record<string, number>> {
    return this.#get(uri).countDigits;
  }

  /** The digits of counts read while the text was empty: what each count keeps room for grows, never shrinks. */
  seeCountDigits(uri: string, digits: Readonly<Record<string, number>>): void {
    const kept = this.#get(uri).countDigits;
    const wider = Object.entries(digits).filter(
      ([key, count]) => count > (kept[key] ?? 0),
    );
    if (wider.length > 0)
      this.#measure(uri, {
        countDigits: { ...kept, ...Object.fromEntries(wider) },
      });
  }

  /** The list's editor closed: the text and health picked in it go. */
  closed(uri: string): void {
    const state = this.#lists.get(uri);
    if (!state) return;
    const { text, health, refusal: _, ...kept } = state;
    if (text === undefined && health === undefined) return;
    this.#lists.set(uri, kept);
    this.changes.emit();
  }

  /** Asks the list's filter field to take the focus. */
  focus(uri: string): void {
    this.#update(uri, { focus: true });
  }

  wantsFocus(uri: string): boolean {
    return this.#get(uri).focus;
  }

  /** The filter field took the focus it was asked to take. */
  focused(uri: string): void {
    if (this.#get(uri).focus) this.#update(uri, { focus: false });
  }
}
