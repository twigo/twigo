import type { Cell, Column, Gvr, Row, ValueCount } from "@twigo/protocol";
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
  /** Rows take their health from this column: the list counts and filters by it. */
  readonly health: boolean;
  /** The tone of an abnormal value; healthy values have none. */
  readonly tone?: (text: string) => Tone | undefined;
  /** Whether a value of this health column says the object ran to completion, so its row's ratios are not short. */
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
   * says it in place of its health column's word and in its tone, and the
   * column is drawn nowhere.
   */
  readonly problem: boolean;
  /** Its words narrow at their last `-`, so that the tail that tells them apart stays and the tooltip has the whole word. */
  readonly cutInMiddle: boolean;
  /**
   * The core joins it to the rows from the pods of their workloads, outside the
   * server's columns: its words say each row's health, as the list counts and
   * filters by, and the column is drawn nowhere.
   */
  readonly joined: boolean;
  /** Its ratio draws in the tone of its row's health, which another column says, in place of its own. */
  readonly followsRow: boolean;
  /** Its cell is the word the object's page names its health by, where the kind's health column is not printed. */
  readonly word: boolean;
}

/** The order columns leave a narrowing list: `ColumnRule.drop`. */
const DROP = {
  node: 1,
  memory: 2,
  cpu: 3,
  age: 4,
  namespace: 5,
  restarts: 6,
  ready: 7,
  health: 8,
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
    health: {
      cell: "text",
      health: true,
      joined: true,
      tone: joinedHealth,
      drop: DROP.health,
    },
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

/** What a list that joins the pods of its rows says of one: `failing`, `pending`, else `healthy`. */
function joinedHealth(text: string): Tone | undefined {
  if (text === HEALTH.error.name) return "error";
  return text === HEALTH.warn.name ? "warn" : undefined;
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
  Name: { cell: "name", width: 160, grow: true, coverable: false },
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

/** The column the core joins to the list of a kind that owns pods. */
const JOINED_COLUMN = "Health";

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
    health: true,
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
    health: true,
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
    health: true,
    tone: statusTone,
    recedes: true,
    drop: DROP.health,
  },
  "helm.sh/releases/Problem": { problem: true, drop: DROP.health },
  "apps/deployments/Ready": {
    cell: "ratio",
    width: 64,
    align: "end",
    tone: ratio,
    recedes: true,
    followsRow: true,
    word: true,
    drop: DROP.health,
  },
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
    health: false,
    recedes: false,
    metric: false,
    flash: true,
    ticks,
    drop: 0,
    coverable: true,
    problem: false,
    cutInMiddle: false,
    joined: false,
    followsRow: false,
    word: false,
    ...BY_KIND[column.kind],
    ...BY_NAME[column.name],
    ...BY_RESOURCE[key(gvr, column.name)],
  };
  return { ...rule, figures: numeric || FIGURE_CELLS.has(rule.cell) };
}

function ruleColumn(
  gvr: Gvr,
  is: (rule: Partial<ColumnRule>) => boolean,
): string | undefined {
  const prefix = `${gvr.group}/${gvr.resource}/`;
  const found = Object.entries(BY_RESOURCE).find(
    ([id, rule]) => id.startsWith(prefix) && is(rule),
  );
  return found?.[0].slice(prefix.length);
}

/** The column that carries a resource's health, which its list counts and filters by. */
export function statusColumn(gvr: Gvr): string | undefined {
  return joins(gvr)
    ? JOINED_COLUMN
    : ruleColumn(gvr, (rule) => rule.health === true);
}

/** The column whose printed cell is the word an object's page names its health by: a status column the server prints, or the ratio a Deployment's rule names; none for a kind whose health is joined and prints none. */
export function wordColumn(gvr: Gvr): string | undefined {
  return (
    ruleColumn(gvr, (rule) => rule.word === true) ??
    ruleColumn(gvr, (rule) => rule.health === true)
  );
}

/** The tone of a value in a column, if it is abnormal. */
export function cellTone(
  gvr: Gvr,
  column: string,
  text: string,
): Tone | undefined {
  return column === JOINED_COLUMN && joins(gvr)
    ? joinedHealth(text)
    : BY_RESOURCE[key(gvr, column)]?.tone?.(text);
}

function healthText(
  health: string,
  columns: readonly Column[],
  row: Row,
): string | undefined {
  const status: Cell | undefined =
    row.cells[columns.findIndex((column) => column.name === health)];
  return typeof status === "string" ? status : undefined;
}

/** The tone of a row's value in its resource's health column, if it is abnormal. */
export function rowTone(
  gvr: Gvr,
  health: string | undefined,
  columns: readonly Column[],
  row: Row,
): Tone | undefined {
  if (health === undefined) return undefined;
  const status = healthText(health, columns, row);
  return status === undefined ? undefined : cellTone(gvr, health, status);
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

/** Whether a value of a resource's health column says the object ran to completion. */
export function cellFinished(gvr: Gvr, column: string, text: string): boolean {
  return BY_RESOURCE[key(gvr, column)]?.finished?.(text) === true;
}

/** Whether a row's value in its resource's health column says the object ran to completion. */
export function rowFinished(
  gvr: Gvr,
  health: string | undefined,
  columns: readonly Column[],
  row: Row,
): boolean {
  if (health === undefined) return false;
  const status = healthText(health, columns, row);
  return status !== undefined && cellFinished(gvr, health, status);
}

/** A row's health by its status column: healthy, or the tone of an abnormal state. */
export type Health = "ok" | "warn" | "error";

export const HEALTH: Readonly<
  Record<Health, { readonly name: string; readonly title: string }>
> = {
  ok: { name: "healthy", title: "Healthy" },
  warn: { name: "pending", title: "Pending" },
  error: { name: "failing", title: "Failing" },
};

export interface HealthCount {
  readonly health: Health;
  readonly count: number;
  readonly values: readonly ValueCount[];
}

/** The status column's values by health, each with its rows. */
export function byHealth(
  gvr: Gvr,
  column: string,
  counts: readonly ValueCount[],
): Readonly<Record<Health, HealthCount>> {
  const result: Record<Health, HealthCount> = {
    ok: { health: "ok", count: 0, values: [] },
    warn: { health: "warn", count: 0, values: [] },
    error: { health: "error", count: 0, values: [] },
  };
  for (const value of counts) {
    const tone = cellTone(gvr, column, value.value);
    const health: Health = tone === "error" || tone === "warn" ? tone : "ok";
    const current = result[health];
    result[health] = {
      health,
      count: current.count + value.count,
      values: [...current.values, value],
    };
  }
  return result;
}

/** A health's values, sorted, so counts that swap keep the list's query. */
export function healthValues(count: HealthCount): string[] {
  return count.values.map((value) => value.value).sort();
}

/** The worst health among counts, for a dot that sums a list or a group up. */
export function worstHealth(
  counts: Readonly<Record<Health, HealthCount>>,
): Health {
  if (counts.error.count > 0) return "error";
  if (counts.warn.count > 0) return "warn";
  return "ok";
}
