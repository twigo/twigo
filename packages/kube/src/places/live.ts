import {
  isRefused,
  ListView,
  showsRows,
  type Gvr,
  type ListQuery,
  type ValueCount,
} from "@twigo/protocol";
import { Changes, type Workbench } from "@twigo/workbench";
import { kindKey } from "../kinds";
import type { Asked } from "./wanted";

/** The kinds whose trouble the side bar says, by `group/resource`: these always, */
export const ALWAYS_LIVE: readonly string[] = ["/pods", "/nodes"];
/** and these while their caption is open. */
export const WORKLOAD_LIVE: readonly string[] = [
  "apps/deployments",
  "apps/statefulsets",
  "apps/daemonsets",
  "batch/jobs",
];

/** How long an access review that failed waits before it is asked again. */
const REVIEW_RETRY_MS = 60_000;

/** A list to count, by the id of its row, so that its numbers stay while its query changes. */
export interface Counted {
  readonly id: string;
  readonly query: ListQuery;
}

/** How many a list holds, and how they stand by its status column. */
export interface Tally {
  readonly total: number;
  readonly counts: readonly ValueCount[];
}

/** A tally as the side bar reads it: stale where it answers a scope, or a query, before the one asked now. */
export interface Read extends Tally {
  readonly stale: boolean;
}

interface Answer {
  readonly query: string;
  readonly tally: Tally | null;
}

type Host = Pick<
  Workbench,
  "backend" | "frames" | "spaces" | "sideBar" | "credentials"
>;

/**
 * The lists the side bar counts so that it can say what fails: views with no
 * window (ARCHITECTURE 3.4), open only while the side bar shows, only for the
 * active space and only for what a source asks. A list of every namespace is
 * opened only where the person may list its kind in them all, since the core
 * would else read it one namespace at a time.
 */
export class LiveCounts implements Asked<Counted> {
  readonly changes = new Changes();
  readonly #wanted = new Map<
    string,
    { readonly space: string; readonly lists: readonly Counted[] }
  >();
  /** The open views, all of the active space, by id. */
  readonly #open = new Map<
    string,
    { readonly space: string; readonly query: string; readonly view: ListView }
  >();
  /** Each space's last answers, by id, each with the query it answered; a null tally is a list that cannot be read, which is no zero. */
  readonly #tallies = new Map<string, Map<string, Answer>>();
  /** Whether the person may list a kind in every namespace of a space. */
  readonly #allowed = new Map<string, Map<string, boolean>>();
  /** The access review on its way for each space. */
  readonly #reviews = new Map<string, object>();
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
      // A credential that came may read what was refused.
      this.#allowed.clear();
      this.#reviews.clear();
      for (const [id, { space, view }] of this.#open) {
        if (this.#tallies.get(space)?.get(id)?.tally !== null) continue;
        view.close();
        this.#open.delete(id);
      }
      this.#sync();
    });
  }

  want(owner: string, space: string, lists: readonly Counted[]): void {
    this.#wanted.set(owner, { space, lists });
    this.#sync();
  }

  release(owner: string): void {
    this.#wanted.delete(owner);
    this.#sync();
  }

  /** Drops what a space's cluster said, as it is closed or its context reaches another cluster: a list still asked for opens anew with the next ask. */
  forget(space: string): void {
    this.#tallies.delete(space);
    this.#allowed.delete(space);
    this.#reviews.delete(space);
    for (const [id, open] of this.#open) {
      if (open.space !== space) continue;
      open.view.close();
      this.#open.delete(id);
    }
  }

  get(space: string, { id, query }: Counted): Read | undefined {
    const answer = this.#tallies.get(space)?.get(id);
    if (!answer?.tally) return undefined;
    return { ...answer.tally, stale: answer.query !== JSON.stringify(query) };
  }

  /** A list's last numbers, whatever query they answered. */
  last(space: string, id: string): Tally | undefined {
    return this.#tallies.get(space)?.get(id)?.tally ?? undefined;
  }

  /** Whether a list has said what it holds, or that it cannot be read. */
  answered(space: string, id: string): boolean {
    return this.#tallies.get(space)?.has(id) ?? false;
  }

  #sync(): void {
    const space = this.workbench.sideBar.shown
      ? this.workbench.spaces.active?.id
      : undefined;
    const wanted = new Map<string, ListQuery>();
    for (const asked of this.#wanted.values()) {
      if (asked.space !== space) continue;
      for (const { id, query } of asked.lists) wanted.set(id, query);
    }
    for (const [id, open] of this.#open) {
      const query = wanted.get(id);
      if (open.space === space && JSON.stringify(query) === open.query)
        continue;
      open.view.close();
      this.#open.delete(id);
    }
    if (space === undefined) return;
    const unreviewed: Gvr[] = [];
    for (const [id, query] of wanted) {
      if (this.#open.has(id)) continue;
      if (query.namespaces.length === 0) {
        const allowed = this.#allowed.get(space)?.get(kindKey(query.gvr));
        if (allowed === undefined) unreviewed.push(query.gvr);
        else if (!allowed) this.#set(space, id, JSON.stringify(query), null);
        if (!allowed) continue;
      }
      this.#open.set(id, this.#view(space, id, query));
    }
    if (unreviewed.length > 0 && !document.hidden)
      this.#review(space, unreviewed);
  }

  #view(space: string, id: string, query: ListQuery) {
    const { backend, frames } = this.workbench;
    const view = new ListView(backend, frames, query);
    const asked = JSON.stringify(query);
    view.setWindow(0, 0);
    view.subscribe(() => {
      const { status, total, counts } = view.getSnapshot();
      if (showsRows(status)) this.#set(space, id, asked, { total, counts });
      else if (isRefused(status)) this.#set(space, id, asked, null);
    });
    return { space, query: asked, view };
  }

  #set(space: string, id: string, query: string, tally: Tally | null): void {
    let answers = this.#tallies.get(space);
    if (!answers)
      this.#tallies.set(space, (answers = new Map<string, Answer>()));
    const before = answers.get(id);
    const same =
      before?.query === query &&
      (before.tally === tally ||
        (!!before.tally &&
          !!tally &&
          before.tally.total === tally.total &&
          before.tally.counts === tally.counts));
    if (same) return;
    answers.set(id, { query, tally });
    this.changes.emit();
  }

  /** Asks once about every live kind, and about those of `wanted` beyond them. */
  #review(space: string, wanted: readonly Gvr[]): void {
    if (this.#reviews.has(space)) return;
    const kinds = new Map(
      [...ALWAYS_LIVE, ...WORKLOAD_LIVE].map((key) => {
        const [group = "", resource = ""] = key.split("/");
        return [key, { group, resource }];
      }),
    );
    for (const gvr of wanted) kinds.set(kindKey(gvr), gvr);
    const known = this.#allowed.get(space) ?? new Map<string, boolean>();
    const asked = [...kinds].filter(([key]) => !known.has(key));
    const review = {};
    this.#reviews.set(space, review);
    this.workbench.backend
      .invoke("access_review", {
        space,
        namespace: null,
        checks: asked.map(([, { group, resource }]) => ({
          verb: "list",
          group,
          resource,
          subresource: null,
          name: null,
        })),
      })
      .then(
        (answers) => {
          if (this.#reviews.get(space) !== review) return;
          this.#reviews.delete(space);
          for (const [index, [key]] of asked.entries())
            known.set(key, answers[index] === true);
          this.#allowed.set(space, known);
          this.#sync();
        },
        () => {
          setTimeout(() => {
            if (this.#reviews.get(space) !== review) return;
            this.#reviews.delete(space);
            this.#sync();
          }, REVIEW_RETRY_MS);
        },
      );
  }
}
