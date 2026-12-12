import type { Gvr, Parts } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import {
  filters,
  open,
  refuseLowPowerMode,
  sleep,
  VISIBLE_MS,
  type Filters,
} from "./driver";
import type { ListProbe, Probe } from "./probe";

/** From the click that opens the list, as long as a part may take to be ready before the case reports it unready. */
const READY_CAP_MS = 120_000;
/** Longer than the harness's settling and its five samples of memory, 18 s together, which nothing checks. */
const MEMORY_MS = 25_000;
/**
 * From the click that opens the list until the upstreams of the home, which
 * hides then, are gone: the hub keeps an upstream 60 s after its last
 * subscriber leaves (`LINGER` in `crates/twigo-cache/src/hub.rs`), and 5 s
 * more cover the timer.
 */
const HOME_LINGERED_OUT_MS = 65_000;

interface Spec {
  /** The list's resource, the pods' where none is named. */
  gvr?: Gvr;
  /** The namespaces the list is opened on, else the space's own scope. */
  namespaces?: readonly string[];
  /** A text to filter the list by and clear, shown only by the case that measures it. */
  filter?: string;
  /**
   * Holds the list until the home's upstreams have lingered out before it
   * reports it settled, so that the memory sampled is the list's own.
   */
  homeLingeredOut?: boolean;
}

/**
 * What `TWIGO_BENCH_CASE` may name. The reader cases open the space of the
 * reader's own kubeconfig, which the harness writes, on its scope.
 */
export const CASES: Record<string, Spec> = {
  five: {
    namespaces: [
      "scale-008",
      "scale-009",
      "scale-010",
      "scale-011",
      "scale-012",
    ],
    filter: "scale-010",
  },
  "reader-30": {},
  "reader-100": {},
  "reader-300": {},
  deployments: {
    gvr: { group: "apps", version: "v1", resource: "deployments" },
    homeLingeredOut: true,
  },
};

/** The parts of the list at one moment, the ones that are not ready by their state. */
export interface Settled {
  count: number;
  omitted: number;
  unready: Record<string, number>;
}

/** What `case.json` holds, for `twigo-bench report` to read. */
export interface CaseResults {
  rows: number;
  firstPaintMs: number;
  /** In Unix milliseconds, for the report to read the time since the app was started. */
  firstRowsAt: number;
  /** From the click until the list was ready with every part, or null when `READY_CAP_MS` passed first. */
  readyMs: number | null;
  parts: Settled;
  filter: Filters | null;
}

export function settled({ count, omitted, unready }: Parts): Settled {
  const states: Record<string, number> = {};
  for (const { state } of unready) {
    states[state.state] = (states[state.state] ?? 0) + 1;
  }
  return { count, omitted, unready: states };
}

/**
 * Resolves with the arrival time of the first batch that says the list is
 * ready with every part (`ListProbe.readyAt`), or with null once `ms` has
 * passed.
 */
export function allReady(list: ListProbe, ms: number): Promise<number | null> {
  if (list.readyAt !== undefined) return Promise.resolve(list.readyAt);
  return new Promise((resolve) => {
    const finish = (at: number | null) => {
      stop();
      clearTimeout(timer);
      resolve(at);
    };
    const timer = setTimeout(() => {
      finish(null);
    }, ms);
    const stop = list.listen(() => {
      if (list.readyAt !== undefined) finish(list.readyAt);
    });
  });
}

/**
 * Opens the case's list, a pod list unless the case names another, times its
 * first rows and the wait for every part to be ready, filters it if the case
 * does, and holds it for the harness to sample memory and CPU: `steady` runs
 * once the list is settled, `visible` once the driver only sleeps. It fails
 * where Low Power Mode is on before it measures anything.
 */
export async function driveCase(
  workbench: Workbench,
  probe: Probe,
  {
    name,
    space,
    steady,
    visible,
    lowPowerMode,
  }: {
    name: string;
    space: string;
    steady: () => Promise<void>;
    visible: () => Promise<void>;
    lowPowerMode: () => Promise<boolean>;
  },
): Promise<CaseResults> {
  const spec = CASES[name];
  if (!spec) throw new Error(`no case ${name}`);
  await refuseLowPowerMode(lowPowerMode);
  const { list, clicked, firstPaintMs, firstRowsAt } = await open(
    workbench,
    probe,
    space,
    spec.namespaces,
    spec.gvr,
  );
  const readyAt = await allReady(
    list,
    Math.max(0, READY_CAP_MS - (performance.now() - clicked)),
  );
  const { total } = list;
  const parts = list.parts;
  if (!parts) throw new Error("the list's batches named no parts");
  const filter =
    spec.filter === undefined
      ? null
      : await filters(workbench, list, spec.filter);
  if (spec.homeLingeredOut) {
    await sleep(
      Math.max(0, HOME_LINGERED_OUT_MS - (performance.now() - clicked)),
    );
  }
  await steady();
  await sleep(MEMORY_MS);
  await visible();
  await sleep(VISIBLE_MS);
  return {
    rows: total,
    firstPaintMs,
    firstRowsAt,
    readyMs: readyAt === null ? null : readyAt - clicked,
    parts: settled(parts),
    filter,
  };
}
