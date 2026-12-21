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
  readonly at: number;
  /** Not asked again of this scope: refused until the credentials change, or every object came, so it is counted once. */
  settled?: "refused" | "whole";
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
 * visible, a turn a minute, or longer for the requests a turn costs. A kind's
 * last number stands until the next one comes, and a turn that says nothing
 * of it keeps the number of its scope, so that a row does not come back and
 * leave again.
 */
export class KindTotals implements Asked<CountedKind> {
  readonly changes = new Changes();
  readonly #wanted = new Map<
    string,
    { readonly space: string; readonly kinds: readonly CountedKind[] }
  >();
  /** What was last asked of each space's kinds. */
  readonly #asked = new Map<string, Map<string, Ask>>();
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
      this.#asked.delete(space);
      this.#counts.delete(space);
      this.#sync();
    });
    workbench.credentials.changes.subscribe(() => {
      const { ready } = workbench.credentials;
      if (ready === this.#ready) return;
      this.#ready = ready;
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

  /** Asks what is due, and sets the timer for what is due next. */
  #sync(): void {
    clearTimeout(this.#timer);
    const space =
      this.workbench.sideBar.shown && !document.hidden
        ? this.workbench.spaces.active?.id
        : undefined;
    if (space === undefined) return;
    const kinds = new Map<string, CountedKind>();
    for (const wanted of this.#wanted.values()) {
      if (wanted.space !== space) continue;
      for (const kind of wanted.kinds) kinds.set(kindKey(kind.gvr), kind);
    }
    let asked = this.#asked.get(space);
    if (!asked) this.#asked.set(space, (asked = new Map<string, Ask>()));
    const turn = [...kinds].filter(([key, kind]) => {
      const ask = asked.get(key);
      return !(ask?.scope === this.#scopeOf(space, kind) && ask.settled);
    });
    if (turn.length === 0) return;
    const namespaces = this.workbench.spaces.state(space).namespaces;
    const requests = turn.reduce(
      (sum, [, { namespaced }]) =>
        sum + (namespaced ? Math.max(1, namespaces.length) : 1),
      0,
    );
    const every = Math.max(TURN_MS, requests * REQUEST_MS);
    const now = Date.now();
    const due = turn.filter(([key, kind]) => {
      const ask = asked.get(key);
      return ask?.scope !== this.#scopeOf(space, kind) || now - ask.at >= every;
    });
    if (due.length > 0) this.#ask(space, asked, due);
    const next = Math.min(
      ...turn.map(([key]) => (asked.get(key)?.at ?? now) + every),
    );
    this.#timer = setTimeout(() => {
      this.#sync();
    }, next - now);
  }

  #ask(
    space: string,
    asked: Map<string, Ask>,
    kinds: readonly (readonly [string, CountedKind])[],
  ): void {
    const asks = kinds.map(([key, kind]) => {
      const ask: Ask = { scope: this.#scopeOf(space, kind), at: Date.now() };
      asked.set(key, ask);
      return ask;
    });
    const take = (answers: readonly KindCount[]) => {
      const active = this.workbench.spaces.active?.id === space;
      let changed = false;
      for (const [index, [key, kind]] of kinds.entries()) {
        const ask = asks[index];
        if (!ask || this.#asked.get(space)?.get(key) !== ask) continue;
        const { scope } = ask;
        // Dropped, and asked again when its space shows.
        if (!active || this.#scopeOf(space, kind) !== scope) {
          asked.delete(key);
          continue;
        }
        const answer = answers[index] ?? { state: "unknown" };
        if (answer.state === "refused") ask.settled = "refused";
        if (answer.state === "counted" && answer.whole) ask.settled = "whole";
        let counts = this.#counts.get(space);
        if (!counts)
          this.#counts.set(space, (counts = new Map<string, Count>()));
        if (answer.state === "unknown" && counts.get(key)?.scope === scope)
          continue;
        counts.set(key, {
          scope,
          count: answer.state === "counted" ? answer.count : undefined,
        });
        changed = true;
      }
      if (changed) this.changes.emit();
    };
    this.workbench.backend
      .invoke("kinds_count", {
        space,
        namespaces: [...this.workbench.spaces.state(space).namespaces],
        kinds: kinds.map(([, kind]) => kind),
      })
      // A call that fails says nothing of any kind, and the next turn asks again.
      .then(take, () => {
        take([]);
      });
  }
}
