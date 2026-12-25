import type {
  Cell,
  Column,
  ListedRows,
  ListQuery,
  RequestOf,
  Row,
  ValueCount,
} from "@twigo/protocol";
import {
  createFake,
  firstBatch,
  listBatch,
  objectBatch,
  OBJECTS,
  POD_COLUMNS,
  podRow,
  row,
  rowRun,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";
import { stored } from "@twigo/workbench/fake";

/** Every pod the cluster holds: a list shows the first 40 of them, whose counts by Health are `POD_COUNTS`. */
export const POD_TOTAL = 5000;

/** The pods of each health by the Status they print. */
export const POD_STATUSES = {
  healthy: { Running: 4700 },
  failing: { CrashLoopBackOff: 120, ImagePullBackOff: 80, Error: 40 },
  pending: { Pending: 40, ContainerCreating: 20 },
} as const;

export const POD_COUNTS: readonly ValueCount[] = Object.entries(
  POD_STATUSES,
).map(([value, statuses]) => ({
  value,
  count: Object.values<number>(statuses).reduce((sum, each) => sum + each, 0),
}));

const MILLI = 1_000_000;
const MI = 1024 * 1024;

const METERED: readonly Column[] = [
  { name: "CPU", kind: "cpu", priority: 0 },
  { name: "Memory", kind: "memory", priority: 0 },
];

/** Where the core puts the metric columns: before the Age column. */
const AT = POD_COLUMNS.findIndex(({ kind }) => kind === "age");

/** The pods' columns with the metric columns the core joins in while metrics are served. */
export const METERED_POD_COLUMNS: readonly Column[] = [
  ...POD_COLUMNS.slice(0, AT),
  ...METERED,
  ...POD_COLUMNS.slice(AT),
].map((column) =>
  column.name === "Restarts" ? { ...column, printsDuration: true } : column,
);

const NAMESPACES = ["auth", "checkout", "ledger", "payments", "search"];
const APPS = ["api", "worker", "web", "gateway", "indexer"];
const FAILING = ["CrashLoopBackOff", "ImagePullBackOff", "Error"];
const WAITING = ["Pending", "ContainerCreating"];

function statusAt(index: number): string {
  if (index % 13 === 3) return FAILING[Math.floor(index / 13) % 3] ?? "Error";
  if (index % 13 === 8) return WAITING[Math.floor(index / 13) % 2] ?? "Pending";
  return "Running";
}

/**
 * Pods of every namespace in name order, a thirteenth of them failing and a
 * thirteenth waiting, or all of `statuses` when those are given. Each is the
 * `index`th of its own, so the same call names the same pods.
 */
export function pods(
  count: number,
  {
    context = "prod-eu",
    namespaces = NAMESPACES,
    statuses,
  }: {
    context?: string;
    namespaces?: readonly string[];
    statuses?: readonly string[];
  } = {},
): Row[] {
  return Array.from({ length: count }, (_, index) => {
    const namespace = namespaces[index % namespaces.length] ?? "default";
    const app = APPS[Math.floor(index / namespaces.length) % APPS.length];
    const status = statuses
      ? (statuses[index % statuses.length] ?? "Running")
      : statusAt(index);
    const hash = (index * 7919 + 1_000_003).toString(36);
    const suffix = (index * 104_729 + 60_466_176).toString(36).slice(0, 5);
    const name = `${namespace}-${app}-${hash}-${suffix}`;
    const ready = status === "Running" ? "1/1" : "0/1";
    const pod = podRow(name, {
      context,
      namespace,
      ready,
      status,
      restarts: status === "CrashLoopBackOff" ? "5 (3m ago)" : "0",
    });
    const sampled = status === "Running";
    return {
      ...pod,
      cells: [
        ...pod.cells.slice(0, AT),
        sampled ? (25 + ((index * 37) % 475)) * MILLI : null,
        sampled ? (32 + ((index * 53) % 480)) * MI : null,
        ...pod.cells.slice(AT),
      ],
      generated: name.length - suffix.length - hash.length - 1,
    };
  }).sort((a, b) => a.id.localeCompare(b.id));
}

const DEPLOYMENT_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Namespace", kind: "string", priority: 0 },
  { name: "Ready", kind: "string", priority: 0 },
  { name: "Up-to-date", kind: "string", priority: 0 },
  { name: "Available", kind: "string", priority: 0 },
  { name: "Age", kind: "age", priority: 0 },
  { name: "Containers", kind: "string", priority: 1 },
  { name: "Images", kind: "string", priority: 1 },
  { name: "Selector", kind: "string", priority: 1 },
  { name: "Health", kind: "health", priority: 1 },
];

const NODE_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
  { name: "Roles", kind: "string", priority: 0 },
  ...METERED,
  { name: "Age", kind: "age", priority: 0 },
  { name: "Version", kind: "string", priority: 0 },
  { name: "Internal-IP", kind: "string", priority: 1 },
  { name: "External-IP", kind: "string", priority: 1 },
  { name: "OS-Image", kind: "string", priority: 1 },
  { name: "Kernel-Version", kind: "string", priority: 1 },
  { name: "Container-Runtime", kind: "string", priority: 1 },
  { name: "Health", kind: "health", priority: 1 },
];

const CRONJOB_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Namespace", kind: "string", priority: 0 },
  { name: "Schedule", kind: "string", priority: 0 },
  { name: "Timezone", kind: "string", priority: 0 },
  { name: "Suspend", kind: "boolean", priority: 0 },
  { name: "Active", kind: "integer", priority: 0 },
  { name: "Last Schedule", kind: "string", priority: 0 },
  { name: "Age", kind: "age", priority: 0 },
  { name: "Containers", kind: "string", priority: 1 },
  { name: "Images", kind: "string", priority: 1 },
  { name: "Selector", kind: "string", priority: 1 },
];

const CONFIGMAP_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Namespace", kind: "string", priority: 0 },
  { name: "Data", kind: "string", priority: 0 },
  { name: "Age", kind: "age", priority: 0 },
];

const NAME_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
];

function named(
  context: string,
  names: readonly (readonly [namespace: string, name: string])[],
  cells: (name: string) => Cell[],
): Row[] {
  return names.map(([namespace, name]) =>
    row(`${context}/${namespace}/${name}`, [name, namespace, ...cells(name)]),
  );
}

const WORKLOADS = NAMESPACES.flatMap((namespace) =>
  ["api", "worker"].map((app) => [namespace, `${namespace}-${app}`] as const),
);

function deployments(context = "prod-eu"): Row[] {
  return named(context, WORKLOADS, (name) => [
    "3/3",
    "3",
    "3",
    null,
    "app",
    `registry.example/${name}:1.4.2`,
    `app=${name}`,
    "healthy",
  ]);
}

function nodes(context = "prod-eu"): Row[] {
  return Array.from({ length: 6 }, (_, index) => {
    const name = `node-${String(index + 1)}`;
    return row(`${context}/${name}`, [
      name,
      "Ready",
      index === 0 ? "control-plane" : "<none>",
      (500 + index * 130) * MILLI,
      (4 + index) * 1024 * MI,
      null,
      "v1.37.0",
      `10.0.0.${String(index + 1)}`,
      "<none>",
      "Debian GNU/Linux 12",
      "6.1.0",
      "containerd://2.0.0",
      "healthy",
    ]);
  });
}

function cronJobs(context = "prod-eu"): Row[] {
  return named(context, WORKLOADS, () => [
    "*/5 * * * *",
    "<none>",
    false,
    0,
    "3m",
    null,
    "app",
    "registry.example/job:1.0.0",
    "<none>",
  ]);
}

function configMaps(context = "prod-eu"): Row[] {
  return named(context, WORKLOADS, () => ["3", null]);
}

const everyPod = new Map<string, Row[]>();

function allPods(context: string): Row[] {
  const kept = everyPod.get(context) ?? pods(POD_TOTAL, { context });
  everyPod.set(context, kept);
  return kept;
}

const STATUS_COUNTS: readonly ValueCount[] = Object.values(
  POD_STATUSES,
).flatMap((statuses) =>
  Object.entries(statuses).map(([value, count]) => ({ value, count })),
);

interface Kind {
  readonly columns: readonly Column[];
  readonly rows: (context: string) => Row[];
  readonly counts: readonly ValueCount[] | null;
}

const KINDS: Readonly<Record<string, Kind>> = {
  pods: { columns: METERED_POD_COLUMNS, rows: allPods, counts: POD_COUNTS },
  deployments: {
    columns: DEPLOYMENT_COLUMNS,
    rows: deployments,
    counts: null,
  },
  nodes: { columns: NODE_COLUMNS, rows: nodes, counts: null },
  cronjobs: { columns: CRONJOB_COLUMNS, rows: cronJobs, counts: null },
  configmaps: { columns: CONFIGMAP_COLUMNS, rows: configMaps, counts: null },
};

/** How many rows a list's first batch holds: the 40 its first window asks for. */
const FIRST = 40;

/** The rows of a kind's list, cut as the window `[start, end)` of every row the cluster holds. */
function windowOf(query: ListQuery, start: number, end: number) {
  const kind = KINDS[query.gvr.resource];
  if (!kind) return undefined;
  const all = kind.rows(query.space);
  return { kind, total: all.length, rows: all.slice(start, end) };
}

/** The first batch a list of the kinds above opens with: the cluster's first rows of its kind, whatever the query narrows, with the counts the kind records. */
export function listed(query: ListQuery): Pushed<"list_subscribe"> {
  const first = windowOf(query, 0, FIRST);
  if (!first) return firstBatch(NAME_COLUMNS, []);
  return firstBatch(first.kind.columns, first.rows, {
    total: first.total,
    runs: [rowRun(first.total)],
    counts: countsOf(first.kind, query),
  });
}

function countsOf(kind: Kind, { countBy }: ListQuery): ValueCount[] | null {
  if (countBy === "Status" && kind.counts === POD_COUNTS)
    return [...STATUS_COUNTS];
  return kind.counts ? [...kind.counts] : null;
}

const RECORDED: Readonly<Record<string, keyof typeof OBJECTS>> = {
  pods: "pod",
  deployments: "deployment",
  nodes: "node",
  configmaps: "configmap",
  cronjobs: "cronjob",
  secrets: "secret",
  services: "service",
  daemonsets: "daemonset",
  statefulsets: "statefulset",
  replicasets: "replicaset",
  jobs: "job",
  ingresses: "ingress",
  persistentvolumeclaims: "pvc",
};

/** The object a kind has recorded, or `of` when the test names the recorded object it means, under the name and namespace asked for. */
export function opened(
  { object, parts }: RequestOf<"object_open">,
  of: keyof typeof OBJECTS = RECORDED[object.gvr.resource] ?? "pod",
): Pushed<"object_open"> {
  const recorded = OBJECTS[of];
  const manifest = JSON.parse(recorded.manifest) as {
    metadata: { name: string; namespace?: string };
  };
  const recordedNamespace = manifest.metadata.namespace;
  const overview = JSON.parse(
    JSON.stringify(recorded.overview)
      .split(manifest.metadata.name)
      .join(object.name),
    (key, value: unknown) =>
      key === "namespace" && value === recordedNamespace && object.namespace
        ? object.namespace
        : value,
  ) as typeof recorded.overview;
  manifest.metadata.name = object.name;
  if (object.namespace !== null) manifest.metadata.namespace = object.namespace;
  return objectBatch({
    overview: parts.overview ? overview : null,
    manifest: parts.manifest ? JSON.stringify(manifest) : null,
  });
}

/** `rows` of pods, as `list_query` answers a read of the first rows of a list. */
function listedRows(
  rows: readonly Row[],
  rest: Partial<ListedRows> = {},
): ListedRows {
  return {
    total: rows.length,
    columns: [...POD_COLUMNS],
    rows: [...rows],
    counts: null,
    status: { state: "ready" },
    parts: { count: 1, unready: [], omitted: 0 },
    ...rest,
  };
}

/** The first rows of a list, as `list_query` reads them. */
function queried({
  query,
  rows,
}: {
  query: ListQuery;
  rows: number;
}): ListedRows {
  const first = windowOf(query, 0, rows);
  return listedRows(first?.rows ?? [], {
    total: first?.total ?? 0,
    columns: [...(first?.kind.columns ?? NAME_COLUMNS)],
  });
}

/**
 * Serves the lists of `listed` to every list the webview opens, the first
 * batch pushed after the open call returns, as a core's never comes inside
 * it, and the object of `opened` to every object. It answers each open with
 * the number of its kind opened so far, and a first-rows query with
 * `queried`.
 */
export function serving(fake: FakeBackend): FakeBackend {
  fake.reply("list_subscribe", (query, stream) => {
    queueMicrotask(() => {
      stream.push(listed(query));
    });
    return fake.streams("list_subscribe").length;
  });
  fake.reply("object_open", (open, stream) => {
    queueMicrotask(() => {
      stream.push(opened(open));
    });
    return fake.streams("object_open").length;
  });
  fake.reply("list_query", queried);
  return fake;
}

/**
 * `serving`, and the windows the webview asks for: the cluster's rows of the
 * window it scrolls to, which a new view gets again. What a text, a health or
 * a sort leaves in the list is the core's: a view is answered with the same
 * rows in the same order, and a test that depends on the change pushes the
 * batch it means.
 */
export function viewing(fake: FakeBackend): FakeBackend {
  serving(fake);
  const windows = new Map<number, { start: number; end: number }>();
  const serve = (id: number) => {
    const list = fake.streams("list_subscribe").find((each) => each.id === id);
    if (!list) return;
    const { start, end } = windows.get(id) ?? { start: 0, end: FIRST };
    const held = windowOf(list.request, start, end);
    if (!held) return;
    queueMicrotask(() => {
      list.push(
        listBatch({
          total: held.total,
          counts: countsOf(held.kind, list.request),
          window: { start, items: held.rows.map((each) => each.id) },
          runs: [rowRun(held.total)],
          upserts: held.rows,
        }),
      );
    });
  };
  fake.reply("list_set_window", ({ id, start, end }) => {
    windows.set(id, { start, end });
    serve(id);
    return null;
  });
  fake.reply("list_set_view", ({ id }) => {
    serve(id);
    return null;
  });
  return fake;
}

/** Every list the webview opens starts with `first`, or with what it makes of the query. */
export function answering(
  fake: FakeBackend,
  first:
    Pushed<"list_subscribe"> | ((query: ListQuery) => Pushed<"list_subscribe">),
): FakeBackend {
  fake.reply("list_subscribe", (query, stream) => {
    queueMicrotask(() => {
      stream.push(typeof first === "function" ? first(query) : first);
    });
    return fake.streams("list_subscribe").length;
  });
  return fake;
}

/**
 * A window opened after `fake`'s: it starts with the state `fake` was told to
 * keep, as the app's state file holds it between two runs.
 */
export function restarted(
  fake: FakeBackend,
  next: FakeBackend = serving(createFake()),
): FakeBackend {
  next.reply("state_load", stored(fake));
  return next;
}
