import {
  isRefused,
  ListView,
  showsRows,
  type Gvr,
  type ListQuery,
  type ValueCount,
} from "@twigo/protocol";
import { heldIn, lostIn, type Connections } from "../connection";
import { kindKey } from "../kinds";
import { Asked, mapOf, type Host } from "./wanted";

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

interface Open {
  readonly space: string;
  readonly query: string;
  readonly view: ListView;
}

/**
 * The lists the side bar counts so that it can say what fails: views with no
 * window (ARCHITECTURE 3.4), open while they are asked for. A list of every
 * namespace is opened only where the person may list its kind in them all,
 * since the core would else read it one namespace at a time.
 */
export class LiveCounts extends Asked<Counted> {
  /** The open views, all of the active space, by id. */
  readonly #open = new Map<string, Open>();
  /** Each space's last answers, by id, each with the query it answered; a null tally is a list that cannot be read, which is no zero. */
  readonly #tallies = new Map<string, Map<string, Answer>>();
  /** Whether the person may list a kind in every namespace of a space. */
  readonly #allowed = new Map<string, Map<string, boolean>>();
  /** The access review on its way for each space. */
  readonly #reviews = new Map<string, object>();
  readonly #connections: Connections;

  constructor(workbench: Host, connections: Connections) {
    super(workbench);
    this.#connections = connections;
  }

  /** Its lists close with the next ask, which names none while the space's resources are not known. */
  override forget(space: string): void {
    this.#tallies.delete(space);
    this.#allowed.delete(space);
    this.#reviews.delete(space);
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

  protected override renew(): void {
    this.#allowed.clear();
    this.#reviews.clear();
    this.#close(
      ({ space }, id) => this.#tallies.get(space)?.get(id)?.tally === null,
    );
  }

  protected override sync(): void {
    const { space, items = [] } = this.asked ?? {};
    const wanted = new Map(items.map(({ id, query }) => [id, query]));
    this.#close(
      (open, id) =>
        open.space !== space || open.query !== JSON.stringify(wanted.get(id)),
    );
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

  #close(which: (open: Open, id: string) => boolean): void {
    for (const [id, open] of this.#open) {
      if (!which(open, id)) continue;
      open.view.close();
      this.#connections.say(open.view, open.space, undefined, false);
      this.#open.delete(id);
    }
  }

  #view(space: string, id: string, query: ListQuery): Open {
    const { backend, frames } = this.workbench;
    const view = new ListView(backend, frames, query);
    const asked = JSON.stringify(query);
    view.setWindow(0, 0);
    view.subscribe(() => {
      const snapshot = view.getSnapshot();
      const { status, total, counts } = snapshot;
      this.#connections.say(
        view,
        space,
        lostIn(snapshot, query.gvr),
        heldIn(snapshot) === "live",
      );
      if (showsRows(status)) this.#set(space, id, asked, { total, counts });
      else if (isRefused(status)) this.#set(space, id, asked, null);
    });
    return { space, query: asked, view };
  }

  #set(space: string, id: string, query: string, tally: Tally | null): void {
    const answers = mapOf(this.#tallies, space);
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
          this.sync();
        },
        () => {
          setTimeout(() => {
            if (this.#reviews.get(space) !== review) return;
            this.#reviews.delete(space);
            this.sync();
          }, REVIEW_RETRY_MS);
        },
      );
  }
}
