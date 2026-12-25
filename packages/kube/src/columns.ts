import type {
  Cell,
  Column,
  Gvr,
  Row,
  RowHealth,
  Sort,
  ValueCount,
} from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import { IN_FLIGHT_RELEASE, statusTone } from "./helm/status";

/** How a cell draws its text (ARCHITECTURE 4.4). */
export type CellKind =
  /** An object's name: what precedes its generated part, the hash, and the last segment. */
  | "name"
  /** A state: a dot in its tone, and the text coloured when abnormal. */
  | "status"
  /** `ready/total`, pending while short of its total. */
  | "ratio"
  /** A count and when it last moved: `3 (28m ago)`. */
  | "restarts"
  /** The time since `created`. */
  | "age"
  /** A time since something else, as the server printed it: `5m`. */
  | "since"
  /** A chart's name and version: `demo-0.1.0`, the name in content and the version in support. */
  | "chart"
  /** Measured CPU, nanocores, as kubectl prints it. */
  | "cpu"
  /** Measured memory, bytes, as kubectl prints it. */
  | "memory"
  /** What an event speaks of, `pod/web-0`: its kind's icon and its name. */
  | "object"
  /** An event's reason, and how many times it has said it. */
  | "reason"
  | "text";

/** What a column of a resource's table does, as data. */
export interface ColumnRule {
  readonly cell: CellKind;
  /** The starting width in px, and the least a growing column takes. */
  readonly width: number;
  /** Takes the free width while the user has not sized it, so it is the column that gives way. */
  readonly grow: boolean;
  readonly align: "start" | "end";
  /** A first click on the header sorts the largest first, as `kubectl top --sort-by` does. */
  readonly descendFirst: boolean;
  /** Places a row rather than says what it is, so it reads in support. */
  readonly secondary: boolean;
  /** Its cells are figures, which line up in tabular numerals. */
  readonly figures: boolean;
  /** Its cells are names of objects, drawn so that I, l and 1 differ. */
  readonly identifier: boolean;
  /** The table can group its rows by the column's values. */
  readonly groups: boolean;
  /** The tone of an abnormal value; healthy values have none. */
  readonly tone?: (text: string) => Tone | undefined;
  /** Whether a status word says the object ran to completion, so that its ratios are not short. */
  readonly finished?: (text: string) => boolean;
  /** In a row with no tone its value reads in support, so that only an abnormal one stands out. */
  readonly recedes: boolean;
  /** A measure of the Metrics API: the list reads it only while it is drawn or sorted by. */
  readonly metric: boolean;
  /** A changed value flashes; a measure that moves at every poll does not. */
  readonly flash: boolean;
  /**
   * Its text is a duration the server printed, or ends in one as a pod's
   * Restarts does, which the core says (`printsDuration`): it is drawn from
   * the moment it stands for, so it grows as an Age does.
   */
  readonly ticks: boolean;
  /**
   * Where the column goes as its list narrows: the lowest leaves first, and
   * among equals the one on the right. A column nobody ranked leaves before
   * every ranked one.
   */
  readonly drop: number;
  /**
   * When it goes, its value reads in the cell of this column instead, which
   * takes `room` px more for it.
   */
  readonly into?: { readonly column: string; readonly room: number };
  /** A hovered row's icons may lie over its cells, as over an age or a measure. */
  readonly coverable: boolean;
  /**
   * Its text is why the row's object cannot be read, as a wire name: the row
   * says it in place of its status word and in its tone, and the column is
   * drawn nowhere.
   */
  readonly problem: boolean;
  /** Its words narrow at their last `-`, so that the tail that tells them apart stays and the tooltip has the whole word. */
  readonly cutInMiddle: boolean;
  /**
   * The core's own column, outside the server's, such as a row's health: drawn
   * nowhere, nor offered by the column chooser.
   */
  readonly internal: boolean;
  /** Its ratio draws in the tone of its row's health, which another column says, in place of its own. */
  readonly followsRow: boolean;
  /** Its cell is the word an object's page names its health by. */
  readonly word: boolean;
  /** The header over it, where that is not the column's name. */
  readonly title?: string;
  /**
   * It says how many of the pods an object wants are ready, which its list
   * draws with the shares of its pods; `over` is the column of the number
   * wanted where its cells do not say it.
   */
  readonly pods?: { readonly over?: string };
  /** Hidden until the person shows it, though the server prints it for every list. */
  readonly startHidden?: boolean;
  /**
   * It names what a row is: it never leaves a narrowing list, the column
   * chooser does not offer it, and a sort by a column that left is noted over it.
   */
  readonly primary?: boolean;
  /** Where it stands among a list's columns, where that is not where the server put it. */
  readonly place?: number;
  /** A lined row's cell of it takes the line under the row too and wraps over both. */
  readonly wraps?: boolean;
  /** The column of how many times its text has been said. */
  readonly times?: string;
}

/** The order columns leave a narrowing list: `ColumnRule.drop`. */
export const DROP = {
  /** The tracks beside the measures, which leave their figures alone before any column goes. */
  tracks: -1,
  node: 1,
  memory: 2,
  cpu: 3,
  age: 4,
  namespace: 5,
  restarts: 6,
  /** The shares beside a ratio of pods, which leave it alone in its column. */
  shares: 7,
  ready: 8,
  health: 9,
} as const;

const BY_KIND: Readonly<Partial<Record<Column["kind"], Partial<ColumnRule>>>> =
  {
    age: { drop: DROP.age },
    cpu: {
      cell: "cpu",
      width: 72,
      align: "end",
      descendFirst: true,
      metric: true,
      flash: false,
      drop: DROP.cpu,
    },
    memory: {
      cell: "memory",
      width: 80,
      align: "end",
      descendFirst: true,
      metric: true,
      flash: false,
      drop: DROP.memory,
    },
    health: { internal: true, tone: healthTone },
    workload: { internal: true, groups: true },
  };

/**
 * What a pod's Status says when it ran to completion: a container's
 * terminated reason `Completed`, else the phase `Succeeded` or `ExitCode:0`
 * ([`printPod`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L975-L979),
 * [its containers](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1075-L1082)).
 * Its containers are no longer meant to be ready: printPod counts one ready
 * only while it runs
 * ([L1086-L1089](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1086-L1089)),
 * so Ready reads `0/1`. A `Completed` beside a container that still runs
 * prints as `Running` or `NotReady`
 * ([L1093-L1101](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1093-L1101)).
 */
const POD_ENDED: ReadonlySet<string> = new Set([
  "Completed",
  "Succeeded",
  "ExitCode:0",
]);

/**
 * A pod's Status as Kubernetes prints it (printPod in kubernetes v1.37.1
 * pkg/printers/internalversion/printers.go): the phase or the pod's
 * reason; a container's waiting or terminated reason, else `Signal:N` or
 * `ExitCode:N`; an init container's the same after `Init:`, or `Init:i/n`
 * while they run; `SchedulingGated`, `NotReady`, `Terminating`, `Unknown`.
 * Kubelets, runtimes and admission keep adding reasons (`OutOfcpu`,
 * `NodeAffinity`), so a status neither healthy nor waiting fails.
 */
const POD_HEALTHY: ReadonlySet<string> = new Set(["Running", ...POD_ENDED]);
const POD_WAITING: ReadonlySet<string> = new Set([
  "Pending",
  "ContainerCreating",
  "PodInitializing",
  "SchedulingGated",
  "NotReady",
  "Terminating",
  "RestartingAllContainers",
]);
const INIT_RUNNING = /^Init:\d+\/\d+$/;

/** A pod's status: what fails, and what waits. */
function podStatus(text: string): Tone | undefined {
  if (INIT_RUNNING.test(text)) return "warn";
  const state = text.startsWith("Init:") ? text.slice("Init:".length) : text;
  if (POD_HEALTHY.has(state)) return undefined;
  return POD_WAITING.has(state) ? "warn" : "error";
}

/** The tone of a word of the core's Health column, a `RowHealth`. */
function healthTone(text: string): "error" | "warn" | undefined {
  if (text === "failing") return "error";
  return text === "pending" ? "warn" : undefined;
}

/** A ratio such as Ready's `1/2` is pending until both sides match. */
function ratio(text: string): Tone | undefined {
  const [ready, total] = text.split("/");
  return ready !== undefined && total !== undefined && ready !== total
    ? "warn"
    : undefined;
}

/** A node's Status: not ready, or never reported, fails. */
function nodeStatus(text: string): Tone | undefined {
  return /^(NotReady|Unknown)/.test(text) ? "error" : undefined;
}

/** States still in flight, whose dot pulses. */
export const IN_FLIGHT = new RegExp(
  `^(ContainerCreating|PodInitializing|Terminating|RestartingAllContainers|Init:\\d+\\/\\d+)$|${IN_FLIGHT_RELEASE.source}`,
);

/** Rules for a column of any kind, by name. */
const BY_NAME: Readonly<Record<string, Partial<ColumnRule>>> = {
  Name: { cell: "name", width: 160, coverable: false, primary: true },
  Ready: { coverable: false },
  Status: { coverable: false },
  Namespace: {
    width: 120,
    secondary: true,
    identifier: true,
    groups: true,
    drop: DROP.namespace,
  },
  Context: { width: 120, secondary: true, groups: true, drop: DROP.namespace },
  Node: { width: 200, identifier: true, groups: true, drop: DROP.node },
};

/** The columns the server prints how many of an object's parts are ready in, and the word for how it does. */
export const READY_COLUMN = "Ready";
export const STATUS_COLUMN = "Status";

/** The column the core gives the list of a kind with a health, which the list counts and filters by. */
export const HEALTH_COLUMN = "Health";

/** The column of a pods list the core names each pod's workload in, which the list groups by. */
export const WORKLOAD_COLUMN = "Workload";

/** The kinds whose lists the core joins to their rows' pods, by `group/resource`, as `joined-kinds-cases.json` says. */
export const JOINING: ReadonlySet<string> = new Set([
  "apps/deployments",
  "apps/statefulsets",
  "apps/daemonsets",
  "apps/replicasets",
  "batch/jobs",
]);

function joins(gvr: Gvr): boolean {
  return JOINING.has(`${gvr.group}/${gvr.resource}`);
}

/** The Ready of a kind that wants a number of pods, which only its list draws as Pods. */
const WANTS_PODS: Partial<ColumnRule> = {
  pods: {},
  recedes: true,
  drop: DROP.health,
};
/** One wanted pods' column that its Ready, drawn as Pods, says already. */
const REPEATS: Partial<ColumnRule> = { startHidden: true };

const EVENT_RESOURCES: readonly string[] = ["/events", "events.k8s.io/events"];

/** An event's columns, as its list reads: when, of what, where, why, and what was said. */
const EVENT: Readonly<Record<string, Partial<ColumnRule>>> = {
  "Last Seen": { width: 72, title: "Seen", place: 1, drop: 3 },
  Object: {
    cell: "object",
    width: 240,
    primary: true,
    place: 2,
    coverable: false,
  },
  Namespace: { place: 3, drop: 1 },
  Reason: {
    cell: "reason",
    width: 180,
    times: "Count",
    place: 4,
    drop: 4,
  },
  Message: {
    width: 240,
    grow: true,
    wraps: true,
    recedes: true,
    place: 5,
    // A warning's second line says it then.
    drop: 2,
  },
  Type: { startHidden: true },
  Name: { primary: false, startHidden: true, width: 240 },
};

const isEvents = ({ group, resource }: Gvr) =>
  EVENT_RESOURCES.includes(`${group}/${resource}`);

/** Rules for one resource's column, by `group/resource/column`, over those by name. */
const BY_RESOURCE: Readonly<Record<string, Partial<ColumnRule>>> = {
  "/pods/Ready": {
    cell: "ratio",
    width: 56,
    align: "end",
    tone: ratio,
    recedes: true,
    drop: DROP.ready,
    into: { column: "Status", room: 24 },
  },
  "/pods/Status": {
    cell: "status",
    width: 168,
    groups: true,
    word: true,
    tone: podStatus,
    finished: (text) => POD_ENDED.has(text),
    recedes: true,
    drop: DROP.health,
  },
  "/pods/Restarts": { cell: "restarts", width: 132, drop: DROP.restarts },
  "/nodes/Status": {
    cell: "status",
    width: 160,
    groups: true,
    word: true,
    tone: nodeStatus,
    recedes: true,
    drop: DROP.health,
  },
  "helm.sh/releases/Namespace": { drop: 1 },
  "helm.sh/releases/App Version": { width: 112, secondary: true, drop: 2 },
  "helm.sh/releases/Updated": { width: 80, drop: 3 },
  "helm.sh/releases/Chart": { cell: "chart", width: 200, drop: 4 },
  "helm.sh/releases/Revision": { width: 80, drop: 5 },
  "helm.sh/releases/Status": {
    cell: "status",
    width: 160,
    cutInMiddle: true,
    groups: true,
    word: true,
    tone: statusTone,
    recedes: true,
    drop: DROP.health,
  },
  "helm.sh/releases/Problem": { problem: true, drop: DROP.health },
  "apps/deployments/Ready": {
    ...WANTS_PODS,
    cell: "ratio",
    width: 64,
    align: "end",
    tone: ratio,
    followsRow: true,
    word: true,
  },
  "apps/deployments/Up-to-date": REPEATS,
  "apps/deployments/Available": REPEATS,
  "apps/statefulsets/Ready": WANTS_PODS,
  "apps/daemonsets/Ready": { ...WANTS_PODS, pods: { over: "Desired" } },
  "apps/daemonsets/Desired": REPEATS,
  "apps/daemonsets/Current": REPEATS,
  "apps/daemonsets/Up-to-date": REPEATS,
  "apps/daemonsets/Available": REPEATS,
  "apps/replicasets/Ready": { ...WANTS_PODS, pods: { over: "Desired" } },
  "apps/replicasets/Desired": REPEATS,
  "apps/replicasets/Current": REPEATS,
  ...Object.fromEntries(
    EVENT_RESOURCES.flatMap((resource) =>
      Object.entries(EVENT).map(([column, rule]) => [
        `${resource}/${column}`,
        rule,
      ]),
    ),
  ),
};

function key(gvr: Gvr, column: string): string {
  return `${gvr.group}/${gvr.resource}/${column}`;
}

/** The cells whose text is figures, whatever the resource. */
const FIGURE_CELLS: ReadonlySet<CellKind> = new Set([
  "ratio",
  "restarts",
  "age",
  "since",
  "cpu",
  "memory",
]);

/** A column's rule: its kind's defaults, then its name's, then its resource's. */
export function columnRule(gvr: Gvr, column: Column): ColumnRule {
  const numeric = column.kind === "integer" || column.kind === "number";
  const age = column.kind === "age";
  const ticks = column.printsDuration === true;
  const rule: Omit<ColumnRule, "figures"> = {
    cell: age ? "age" : ticks ? "since" : "text",
    width: age ? 64 : numeric ? 88 : 140,
    grow: false,
    align: age || numeric ? "end" : "start",
    descendFirst: false,
    secondary: age,
    identifier: false,
    groups: false,
    recedes: false,
    metric: false,
    flash: true,
    ticks,
    drop: 0,
    coverable: true,
    problem: false,
    cutInMiddle: false,
    internal: false,
    followsRow: false,
    word: false,
    ...BY_KIND[column.kind],
    ...BY_NAME[column.name],
    ...BY_RESOURCE[key(gvr, column.name)],
  };
  return { ...rule, figures: numeric || FIGURE_CELLS.has(rule.cell) };
}

/** The order of a list without a sort of the person's, where it is not the core's: a feed reads newest first. */
export function ownSort(gvr: Gvr): Sort | undefined {
  return isEvents(gvr) ? { column: "Last Seen", descending: false } : undefined;
}

/** The columns of a kind that start hidden. */
export function startHidden(gvr: Gvr): readonly string[] {
  const prefix = `${gvr.group}/${gvr.resource}/`;
  return Object.entries(BY_RESOURCE).flatMap(([id, rule]) =>
    id.startsWith(prefix) && rule.startHidden ? [id.slice(prefix.length)] : [],
  );
}

/** The column whose printed cell is the word an object's page names its health by: a status column the server prints, or a Deployment's ratio; none for a kind that prints none. */
export function wordColumn(gvr: Gvr): string | undefined {
  const prefix = `${gvr.group}/${gvr.resource}/`;
  const found = Object.entries(BY_RESOURCE).find(
    ([id, rule]) => id.startsWith(prefix) && rule.word === true,
  );
  return found?.[0].slice(prefix.length);
}

/** The column an embedded list counts its rows by: the health of a kind that owns pods, else its status word. */
export function summaryColumn(gvr: Gvr): string | undefined {
  return joins(gvr) ? HEALTH_COLUMN : wordColumn(gvr);
}

/** The tone of a value in a column, if it is abnormal. */
export function cellTone(
  gvr: Gvr,
  column: string,
  text: string,
): Tone | undefined {
  return column === HEALTH_COLUMN
    ? healthTone(text)
    : BY_RESOURCE[key(gvr, column)]?.tone?.(text);
}

export function hasHealth(columns: readonly Column[]): boolean {
  return columns.some((column) => column.kind === "health");
}

function healthCell(columns: readonly Column[], row: Row): Cell | undefined {
  return row.cells[columns.findIndex((column) => column.kind === "health")];
}

/** The tone of a row that fails or waits. */
export function rowTone(
  columns: readonly Column[],
  row: Row,
): "error" | "warn" | undefined {
  return healthTone(String(healthCell(columns, row)));
}

/** Whether a row's object ran to completion, so its ratios are not short. */
export function rowFinished(columns: readonly Column[], row: Row): boolean {
  return healthCell(columns, row) === "finished";
}

/** Where a resource's column that says why an object cannot be read, or why a request for it failed, sits among its columns; -1 where it has none. */
export function problemColumn(gvr: Gvr, columns: readonly Column[]): number {
  return columns.findIndex(
    (column) => BY_RESOURCE[key(gvr, column.name)]?.problem === true,
  );
}

/** The code in a row's column at `at`, `problemColumn`'s; none for a row with neither. */
export function problemOf(at: number, row: Row): string | undefined {
  const cell = at < 0 ? undefined : row.cells[at];
  return typeof cell === "string" && cell !== "" ? cell : undefined;
}

/** Whether a status word says the object ran to completion. */
export function cellFinished(gvr: Gvr, column: string, text: string): boolean {
  return BY_RESOURCE[key(gvr, column)]?.finished?.(text) === true;
}

/** A health as a list filters by it and a list's URI names it. */
export type Health = "ok" | "warn" | "error";

export const HEALTH: Readonly<
  Record<
    Health,
    {
      readonly name: string;
      readonly title: string;
      /** The words of the Health column it takes in. */
      readonly values: readonly RowHealth[];
    }
  >
> = {
  ok: { name: "healthy", title: "Healthy", values: ["healthy", "finished"] },
  warn: { name: "pending", title: "Pending", values: ["pending"] },
  error: { name: "failing", title: "Failing", values: ["failing"] },
};

const EVENT_HEALTH = {
  warn: { name: "warnings", title: "Warnings" },
  ok: { name: "normal", title: "Normal" },
} as const;

/** What a kind's list calls the healths it tells apart: an event's is its type. */
export function healthWords(
  gvr: Gvr,
): Readonly<Partial<Record<Health, { name: string; title: string }>>> {
  return isEvents(gvr) ? EVENT_HEALTH : HEALTH;
}

/** The rows of each health, from counts by the Health column; a row whose health is not known is in none. */
export function byHealth(
  counts: readonly ValueCount[],
): Readonly<Record<Health, number>> {
  const of = (health: Health) =>
    counts
      .filter(({ value }) =>
        (HEALTH[health].values as readonly string[]).includes(value),
      )
      .reduce((sum, { count }) => sum + count, 0);
  return { ok: of("ok"), warn: of("warn"), error: of("error") };
}
