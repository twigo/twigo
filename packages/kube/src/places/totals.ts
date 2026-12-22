import type { CountedKind, Gvr, KindCount } from "@twigo/protocol";
import type { PlaceNumbers } from "@twigo/workbench";
import { kindKey } from "../kinds";
import { Asked, mapOf } from "./wanted";

/** How often a cluster is asked how many of each kind it holds, at most. */
export const TURN_MS = 60_000;
/** What each request of a turn adds to its length, past {@link TURN_MS}: a namespaced kind is one a namespace. */
export const REQUEST_MS = 250;

/** When a kind was last answered about, and in which scope. */
interface Answered {
  readonly scope: string;
  readonly at: number;
  /** Not asked again of this scope: refused until the credentials change, or every object came, so it is counted once. */
  readonly settled?: "refused" | "whole";
}

/** A kind's last answer: the scope it counted, and the number, none where it was refused or unsaid. */
interface Count {
  readonly scope: string;
  readonly count: number | undefined;
}

/**
 * How many objects of each kind the active space holds (`kinds_count`), for
 * the kinds the side bar shows: asked only while the window is visible, one
 * turn of a cluster at a time, and the next a minute after its answer, or
 * longer for the requests a turn costs. A new scope is asked as soon as the
 * turn under way ends. A kind's last number stands until the next one comes,
 * and a turn that says nothing of it keeps the number of its scope, so that a
 * row does not come back and leave again.
 */
export class KindTotals extends Asked<CountedKind> {
  readonly #answered = new Map<string, Map<string, Answered>>();
  /** The turn under way for each space, whose answer is dropped once another is here, or none. */
  readonly #turns = new Map<string, object>();
  /** Each space's answers, by kind. */
  readonly #counts = new Map<string, Map<string, Count>>();
  /** The groups of each space whose rows have shown, which wait for no number again: kept here, since the rows are mounted anew each time their cluster shows. */
  readonly shown = new Map<string, ReadonlySet<string>>();
  #timer: ReturnType<typeof setTimeout> | undefined;

  override forget(space: string): void {
    this.#answered.delete(space);
    this.#turns.delete(space);
    this.#counts.delete(space);
    this.shown.delete(space);
  }

  /**
   * Takes a number that an open list says of a kind in the space's scope, so
   * that the row has it still once the list closes, and the next turn leaves
   * the kind out.
   */
  learn(space: string, kind: CountedKind, count: number): void {
    const key = kindKey(kind.gvr);
    const scope = this.#scopeOf(space, kind);
    const answered = mapOf(this.#answered, space);
    const { scope: before, settled } = answered.get(key) ?? {};
    const whole = settled === "whole" && before === scope;
    answered.set(key, { scope, at: Date.now(), ...(whole && { settled }) });
    mapOf(this.#counts, space).set(key, { scope, count });
  }

  /** A kind's last number, stale where it counted another scope than the space's. */
  get(space: string, kind: CountedKind): PlaceNumbers | undefined {
    const { scope, count } =
      this.#counts.get(space)?.get(kindKey(kind.gvr)) ?? {};
    if (count === undefined) return undefined;
    const stale = scope !== this.#scopeOf(space, kind);
    return { total: count, ...(stale && { stale }) };
  }

  /** Whether the cluster has answered about a kind, with a number or without. */
  answered(space: string, gvr: Gvr): boolean {
    return this.#counts.get(space)?.has(kindKey(gvr)) ?? false;
  }

  /** The scope a number of the kind is of: a kind of the cluster itself has the one, whatever the space's is. */
  #scopeOf(space: string, { namespaced }: CountedKind): string {
    if (!namespaced) return "";
    return JSON.stringify(this.workbench.spaces.state(space).namespaces);
  }

  protected override renew(): void {
    // A turn under way may be refused by the credential before.
    this.#turns.clear();
    for (const answered of this.#answered.values())
      for (const [key, { settled }] of answered)
        if (settled === "refused") answered.delete(key);
  }

  /** Asks what is due, or sets the timer for what is due next. */
  protected override sync(): void {
    clearTimeout(this.#timer);
    const asked = document.hidden ? undefined : this.asked;
    // The turn under way asks for what is due once it ends.
    if (!asked || this.#turns.has(asked.space)) return;
    const { space, items } = asked;
    const kinds = new Map(items.map((kind) => [kindKey(kind.gvr), kind]));
    const answered = this.#answered.get(space);
    /** What is asked of the space now and again, with when it was last answered in its scope. */
    const turn = [...kinds].flatMap(([key, kind]) => {
      const last = answered?.get(key);
      if (last?.scope !== this.#scopeOf(space, kind)) return [{ kind, at: 0 }];
      return last.settled ? [] : [{ kind, at: last.at }];
    });
    if (turn.length === 0) return;
    const { namespaces } = this.workbench.spaces.state(space);
    const requests = turn.reduce(
      (sum, { kind: { namespaced } }) =>
        sum + (namespaced ? Math.max(1, namespaces.length) : 1),
      0,
    );
    const every = Math.max(TURN_MS, requests * REQUEST_MS);
    const now = Date.now();
    const due = turn.filter(({ at }) => now - at >= every);
    if (due.length > 0) {
      this.#ask(
        space,
        due.map(({ kind }) => kind),
      );
      return;
    }
    this.#timer = setTimeout(
      () => {
        this.sync();
      },
      Math.min(...turn.map(({ at }) => at)) + every - now,
    );
  }

  #ask(space: string, kinds: readonly CountedKind[]): void {
    const turn = {};
    this.#turns.set(space, turn);
    const asks = kinds.map((kind) => ({
      kind,
      scope: this.#scopeOf(space, kind),
    }));
    const take = (answers: readonly KindCount[]) => {
      if (this.#turns.get(space) !== turn) return;
      this.#turns.delete(space);
      const answered = mapOf(this.#answered, space);
      const counts = mapOf(this.#counts, space);
      const at = Date.now();
      let changed = false;
      for (const [index, { kind, scope }] of asks.entries()) {
        // The space has left that scope, and asks again in its own.
        if (scope !== this.#scopeOf(space, kind)) continue;
        const key = kindKey(kind.gvr);
        const answer = answers[index] ?? { state: "unknown" };
        const settled =
          answer.state === "refused"
            ? answer.state
            : answer.state === "counted" && answer.whole
              ? "whole"
              : undefined;
        answered.set(key, { scope, at, ...(settled && { settled }) });
        if (answer.state === "unknown" && counts.get(key)?.scope === scope)
          continue;
        counts.set(key, {
          scope,
          count: answer.state === "counted" ? answer.count : undefined,
        });
        changed = true;
      }
      if (changed) this.changes.emit();
      this.sync();
    };
    this.workbench.backend
      .invoke("kinds_count", {
        space,
        namespaces: [...this.workbench.spaces.state(space).namespaces],
        kinds: [...kinds],
      })
      // A call that fails says nothing of any kind, and the next turn asks again.
      .then(take, () => {
        take([]);
      });
  }
}
