import type { CountedKind, Gvr, KindCount } from "@twigo/protocol";
import { Changes, type Workbench } from "@twigo/workbench";
import { kindKey } from "../kinds";
import type { Asked } from "./wanted";

/** How often a cluster is asked how many of each kind it holds, at most. */
export const TURN_MS = 60_000;
/** What each request of a turn adds to its length, past {@link TURN_MS}: a namespaced kind is one a namespace. */
export const REQUEST_MS = 250;

interface Ask {
  readonly scope: string;
  /** When its answer came. */
  readonly at: number;
  /** Not asked again of this scope: refused until the credentials change, or every object came, so it is counted once. */
  readonly settled?: "refused" | "whole";
}

/** A kind's last answer: the scope it counted, and the number, none where it was refused or unsaid. */
interface Count {
  readonly scope: string;
  readonly count: number | undefined;
}

type Host = Pick<Workbench, "backend" | "spaces" | "sideBar" | "credentials">;

/**
 * How many objects of each kind the active space holds (`kinds_count`), for
 * the kinds the side bar shows: asked while it shows and the window is
 * visible, one turn of a cluster at a time, and the next a minute after its
 * answer, or longer for the requests a turn costs. A new scope is asked as
 * soon as the turn under way ends. A kind's last number stands until the next
 * one comes, and a turn that says nothing of it keeps the number of its
 * scope, so that a row does not come back and leave again.
 */
export class KindTotals implements Asked<CountedKind> {
  readonly changes = new Changes();
  readonly #wanted = new Map<
    string,
    { readonly space: string; readonly kinds: readonly CountedKind[] }
  >();
  /** What was last asked of each space's kinds. */
  readonly #asked = new Map<string, Map<string, Ask>>();
  /** The turn under way for each space, whose answer is dropped once another is here, or none. */
  readonly #turns = new Map<string, object>();
  /** Each space's answers, by kind. */
  readonly #counts = new Map<string, Map<string, Count>>();
  #timer: ReturnType<typeof setTimeout> | undefined;
  #ready: number;

  constructor(private readonly workbench: Host) {
    this.#ready = workbench.credentials.ready;
    const sync = () => {
      this.#sync();
    };
    // A space or a scope that changed comes with the next ask of a source.
    workbench.sideBar.changes.subscribe(sync);
    document.addEventListener("visibilitychange", sync);
    workbench.spaces.onClose((space) => {
      this.forget(space);
      this.#sync();
    });
    workbench.credentials.changes.subscribe(() => {
      const { ready } = workbench.credentials;
      if (ready === this.#ready) return;
      this.#ready = ready;
      // A turn under way may be refused by the credential before.
      this.#turns.clear();
      for (const asked of this.#asked.values())
        for (const [key, { settled }] of asked)
          if (settled === "refused") asked.delete(key);
      this.#sync();
    });
  }

  want(owner: string, space: string, kinds: readonly CountedKind[]): void {
    this.#wanted.set(owner, { space, kinds });
    this.#sync();
  }

  release(owner: string): void {
    this.#wanted.delete(owner);
    this.#sync();
  }

  /** Drops what a space's cluster said, as it is closed or its context reaches another cluster. */
  forget(space: string): void {
    this.#asked.delete(space);
    this.#turns.delete(space);
    this.#counts.delete(space);
  }

  /**
   * Takes a number that an open list says of a kind in the space's scope, so
   * that the row has it still once the list closes, and the next turn leaves
   * the kind out.
   */
  learn(space: string, kind: CountedKind, count: number): void {
    const key = kindKey(kind.gvr);
    const scope = this.#scopeOf(space, kind);
    of(this.#asked, space).set(key, { scope, at: Date.now() });
    of(this.#counts, space).set(key, { scope, count });
  }

  /** A kind's last number, stale where it counted another scope than the space's. */
  get(
    space: string,
    kind: CountedKind,
  ): { readonly count: number; readonly stale: boolean } | undefined {
    const answer = this.#counts.get(space)?.get(kindKey(kind.gvr));
    if (answer?.count === undefined) return undefined;
    return {
      count: answer.count,
      stale: answer.scope !== this.#scopeOf(space, kind),
    };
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

  /** Asks what is due, or sets the timer for what is due next. */
  #sync(): void {
    clearTimeout(this.#timer);
    const space =
      this.workbench.sideBar.shown && !document.hidden
        ? this.workbench.spaces.active?.id
        : undefined;
    // The turn under way asks for what is due once it ends.
    if (space === undefined || this.#turns.has(space)) return;
    const kinds = new Map<string, CountedKind>();
    for (const wanted of this.#wanted.values()) {
      if (wanted.space !== space) continue;
      for (const kind of wanted.kinds) kinds.set(kindKey(kind.gvr), kind);
    }
    const asked = this.#asked.get(space);
    /** When each kind was last answered about in its scope. */
    const turn = [...kinds].flatMap(([key, kind]) => {
      const ask = asked?.get(key);
      if (ask?.scope !== this.#scopeOf(space, kind)) return [{ kind, at: 0 }];
      return ask.settled ? [] : [{ kind, at: ask.at }];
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
        this.#sync();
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
      const asked = of(this.#asked, space);
      const counts = of(this.#counts, space);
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
        asked.set(key, { scope, at, ...(settled && { settled }) });
        if (answer.state === "unknown" && counts.get(key)?.scope === scope)
          continue;
        counts.set(key, {
          scope,
          count: answer.state === "counted" ? answer.count : undefined,
        });
        changed = true;
      }
      if (changed) this.changes.emit();
      this.#sync();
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

/** The map a space has in `maps`, made where it has none. */
function of<T>(maps: Map<string, Map<string, T>>, space: string) {
  let map = maps.get(space);
  if (!map) maps.set(space, (map = new Map<string, T>()));
  return map;
}
