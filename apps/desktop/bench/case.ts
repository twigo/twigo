import type { Gvr, Parts } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import {
  filters,
  open,
  refuseLowPowerMode,
  sleep,
  type Filters,
} from "./driver";
import {
  driveBackground,
  HIDDEN_S,
  type BackgroundResults,
} from "./background";
import { held, type Marks } from "./hold";
import { driveHome, type HomeResults } from "./home";
import { DEPLOYMENTS } from "./kinds";
import { drivePalette, type PaletteResults } from "./palette";
import type { ListProbe, Probe } from "./probe";

/** From the click that opens the list, as long as a part may take to be ready before the case reports it unready. */
const READY_CAP_MS = 120_000;
/**
 * From the click that opens the list until the upstreams of the home, which
 * hides then, are gone: the hub keeps an upstream 60 s after its last
 * subscriber leaves (`LINGER` in `crates/twigo-cache/src/hub.rs`), and 5 s
 * more cover the timer.
 */
const HOME_LINGERED_OUT_MS = 65_000;

interface ListSpec {
  kind: "list";
  /** The list's resource, the pods' where none is named. */
  gvr?: Gvr;
  /** The namespaces the list is opened on, else the space's own scope. */
  namespaces?: readonly string[];
  /** A text to filter the list by and clear, shown only by the case that measures it. */
  filter?: string;
  /**
   * Holds the list until the home's upstreams have lingered out before it
   * reports it settled, so that the memory sampled holds nothing of the home.
   */
  homeLingeredOut?: boolean;
}

interface HomeSpec {
  kind: "home";
}

interface BackgroundSpec {
  kind: "background";
}

interface PaletteSpec {
  kind: "palette";
}

type Spec = ListSpec | HomeSpec | BackgroundSpec | PaletteSpec;

/**
 * What `TWIGO_BENCH_CASE` may name. The reader cases open the space of the
 * reader's own kubeconfig, which the harness writes, on its scope.
 */
export const CASES: Record<string, Spec> = {
  five: {
    kind: "list",
    namespaces: [
      "scale-008",
      "scale-009",
      "scale-010",
      "scale-011",
      "scale-012",
    ],
    filter: "scale-010",
  },
  "reader-30": { kind: "list" },
  "reader-100": { kind: "list" },
  "reader-300": { kind: "list" },
  deployments: {
    kind: "list",
    gvr: DEPLOYMENTS,
    homeLingeredOut: true,
  },
  home: { kind: "home" },
  background: { kind: "background" },
  palette: { kind: "palette" },
};

/** How many contexts the case's kubeconfig lists: the cluster's, and for `background` a copy of it. */
export function contextsOf(name: string | null): number {
  return name !== null && CASES[name]?.kind === "background" ? 2 : 1;
}

/** For how long the case has the window hidden, where it is not the harness's 45 s. */
export function hiddenFor(name: string): number | undefined {
  return CASES[name]?.kind === "background" ? HIDDEN_S : undefined;
}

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
 * Runs the case, whose space is open: what it opens, and the wait for the
 * harness to sample memory and CPU, with `steady` called once what it measures
 * is settled and `visible` once the driver only sleeps. It fails where Low
 * Power Mode is on before it measures anything. `openedAt` is the time the
 * space was asked to open, in `performance.now()` milliseconds.
 */
export async function driveCase(
  workbench: Workbench,
  probe: Probe,
  {
    name,
    space,
    openedAt,
    steady,
    visible,
    lowPowerMode,
  }: Marks & {
    name: string;
    space: string;
    openedAt: number;
    lowPowerMode: () => Promise<boolean>;
  },
): Promise<CaseResults | HomeResults | BackgroundResults | PaletteResults> {
  const spec = CASES[name];
  if (!spec) throw new Error(`no case ${name}`);
  await refuseLowPowerMode(lowPowerMode);
  switch (spec.kind) {
    case "background":
      return driveBackground(workbench, { space, steady });
    case "home":
      return driveHome({ openedAt, steady, visible });
    case "palette":
      return drivePalette(workbench, { steady, visible });
    case "list":
      return driveList(workbench, probe, space, spec, { steady, visible });
  }
}

/**
 * Opens the case's list, a pod list unless the case names another, times its
 * first rows and the wait for every part to be ready, filters it if the case
 * does, and holds it.
 */
async function driveList(
  workbench: Workbench,
  probe: Probe,
  space: string,
  spec: ListSpec,
  marks: Marks,
): Promise<CaseResults> {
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
  await held(marks);
  return {
    rows: total,
    firstPaintMs,
    firstRowsAt,
    readyMs: readyAt === null ? null : readyAt - clicked,
    parts: settled(parts),
    filter,
  };
}
