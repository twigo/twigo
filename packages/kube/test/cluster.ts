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
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";

/** Every pod the cluster holds: a list shows the first 40 of them, whose counts by Status are `POD_COUNTS`. */
export const POD_TOTAL = 5000;

export const POD_COUNTS: readonly ValueCount[] = [
  { value: "Running", count: 4700 },
  { value: "CrashLoopBackOff", count: 120 },
  { value: "ImagePullBackOff", count: 80 },
  { value: "Error", count: 40 },
  { value: "Pending", count: 40 },
  { value: "ContainerCreating", count: 20 },
];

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

export function deployments(context = "prod-eu"): Row[] {
  return named(context, WORKLOADS, (name) => [
    "3/3",
    "3",
    "3",
    null,
    "app",
    `registry.example/${name}:1.4.2`,
    `app=${name}`,
  ]);
}

export function nodes(context = "prod-eu"): Row[] {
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
    ]);
  });
}

export function cronJobs(context = "prod-eu"): Row[] {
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

export function configMaps(context = "prod-eu"): Row[] {
  return named(context, WORKLOADS, () => ["3", null]);
}

const everyPod = new Map<string, Row[]>();

function allPods(context: string): Row[] {
  const kept = everyPod.get(context) ?? pods(POD_TOTAL, { context });
  everyPod.set(context, kept);
  return kept;
}

interface Kind {
  readonly columns: readonly Column[];
  readonly rows: (context: string) => Row[];
  readonly namespaced: boolean;
}

const KINDS: Readonly<Record<string, Kind>> = {
  pods: {
    columns: METERED_POD_COLUMNS,
    rows: allPods,
    namespaced: true,
  },
  deployments: {
    columns: DEPLOYMENT_COLUMNS,
    rows: deployments,
    namespaced: true,
  },
  nodes: { columns: NODE_COLUMNS, rows: nodes, namespaced: false },
  cronjobs: { columns: CRONJOB_COLUMNS, rows: cronJobs, namespaced: true },
  configmaps: {
    columns: CONFIGMAP_COLUMNS,
    rows: configMaps,
    namespaced: true,
  },
};

const namespaceOf = (rowId: string) => rowId.split("/")[1] ?? "";

const tallied = (rows: readonly Row[], at: number): ValueCount[] => {
  const tally = new Map<string, number>();
  for (const { cells } of rows) {
    const value = String(cells[at]);
    tally.set(value, (tally.get(value) ?? 0) + 1);
  }
  return [...tally]
    .map(([value, count]) => ({ value, count }))
    .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value));
};

/**
 * The rows a list of a kind holds and the columns it shows, narrowed to the
 * namespaces the query names, to the rows whose cells hold its plain text
 * and, once the counts are taken, to the values its health picks; one
 * namespace drops the Namespace column. The text dialect, sort, groups and
 * columns are the core's: a test that depends on them pushes the batch it
 * means.
 */
function heldBy(query: ListQuery) {
  const kind = KINDS[query.gvr.resource];
  if (!kind) return undefined;
  const all = kind.rows(query.space);
  const inNamespaces =
    kind.namespaced && query.namespaces.length > 0
      ? all.filter(({ id }) => query.namespaces.includes(namespaceOf(id)))
      : all;
  const text = (query.text ?? "").toLowerCase();
  const matching =
    text === ""
      ? inNamespaces
      : inNamespaces.filter(({ cells }) =>
          cells.some((cell) => String(cell).toLowerCase().includes(text)),
        );
  const status = kind.columns.findIndex(({ name }) => name === "Status");
  const picked = query.values?.values;
  const rows =
    picked && status >= 0
      ? matching.filter(({ cells }) => picked.includes(String(cells[status])))
      : matching;
  const column = kind.columns.findIndex(({ name }) => name === "Namespace");
  const dropped =
    kind.namespaced && query.namespaces.length === 1 && column >= 0;
  const everything =
    query.gvr.resource === "pods" &&
    query.namespaces.length === 0 &&
    text === "";
  return {
    columns: dropped
      ? kind.columns.filter(({ name }) => name !== "Namespace")
      : kind.columns,
    total: rows.length,
    counts:
      status < 0
        ? null
        : everything
          ? [...POD_COUNTS]
          : tallied(matching, status),
    rows: (start: number, end: number) =>
      rows
        .slice(start, end)
        .map((each) =>
          dropped
            ? { ...each, cells: each.cells.filter((_, at) => at !== column) }
            : each,
        ),
  };
}

/** How many rows a list's first batch holds: the 40 its first window asks for. */
const FIRST = 40;

/** The first batch a list of the kinds above opens with: the first rows `heldBy` leaves it, and the counts by Status of a kind that has the column. */
export function listed(query: ListQuery): Pushed<"list_subscribe"> {
  const list = heldBy(query);
  if (!list) return firstBatch(NAME_COLUMNS, []);
  return firstBatch(list.columns, list.rows(0, FIRST), {
    total: list.total,
    counts: list.counts,
  });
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

const POD_STATUS = POD_COLUMNS.findIndex(({ name }) => name === "Status");

const RECORDED_STATUS: Readonly<Record<string, keyof typeof OBJECTS>> = {
  CrashLoopBackOff: "pod-crashing",
  Error: "pod-crashing",
  ImagePullBackOff: "pod-pulling",
  Pending: "pod-pending",
  ContainerCreating: "pod-pending",
};

/** The recorded pod in the state the cluster's pod of that name is in, the healthy one for any other. */
function recordedPod(space: string, namespace: string | null, name: string) {
  const id = `${space}/${namespace ?? ""}/${name}`;
  const cells = allPods(space).find((each) => each.id === id)?.cells;
  const status = cells?.[POD_STATUS];
  if (typeof status !== "string") return "pod";
  return RECORDED_STATUS[status] ?? "pod";
}

/** The object a kind has recorded, under the name and namespace asked for; a pod of the cluster's pods is the one that matches its status. */
export function opened({
  object,
  parts,
}: RequestOf<"object_open">): Pushed<"object_open"> {
  const recorded =
    OBJECTS[
      object.gvr.resource === "pods"
        ? recordedPod(object.space, object.namespace, object.name)
        : (RECORDED[object.gvr.resource] ?? "pod")
    ];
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
export function queried({
  query,
  rows,
}: {
  query: ListQuery;
  rows: number;
}): ListedRows {
  const list = heldBy(query);
  return listedRows(list?.rows(0, rows) ?? [], {
    total: list?.total ?? 0,
    columns: [...(list?.columns ?? NAME_COLUMNS)],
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
 * `serving`, and the views the webview asks for, as the core answers them: the
 * rows of the window it scrolls to, those that entered it or all of them for
 * a new view, narrowed by the view's text and health as `heldBy` does, and in
 * the order the cluster holds them, whatever the sort.
 */
export function viewing(fake: FakeBackend): FakeBackend {
  serving(fake);
  const windows = new Map<number, { start: number; end: number }>();
  const views = new Map<
    number,
    Pick<RequestOf<"list_set_view">, "text" | "values">
  >();
  const shown = new Map<number, ReadonlySet<string>>();
  const serve = (id: number, whole: boolean) => {
    const list = fake.streams("list_subscribe").find((each) => each.id === id);
    if (!list) return;
    const held = heldBy({ ...list.request, ...views.get(id) });
    if (!held) return;
    const { start, end } = windows.get(id) ?? { start: 0, end: FIRST };
    const rows = held.rows(start, end);
    const before = whole ? new Set<string>() : (shown.get(id) ?? new Set());
    shown.set(id, new Set(rows.map((each) => each.id)));
    queueMicrotask(() => {
      list.push(
        listBatch({
          total: held.total,
          counts: held.counts,
          window: { start, ids: rows.map((each) => each.id) },
          upserts: rows.filter((each) => !before.has(each.id)),
        }),
      );
    });
  };
  fake.reply("list_set_window", ({ id, start, end }) => {
    windows.set(id, { start, end });
    serve(id, false);
    return null;
  });
  fake.reply("list_set_view", ({ id, text, values }) => {
    views.set(id, { text, values });
    serve(id, true);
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
  const app = new Map<string, string>();
  const spaces = new Map<string, Map<string, string>>();
  for (const entries of fake.requests("state_set")) {
    for (const { space, key, value } of entries) {
      const kept =
        space === null ? app : (spaces.get(space) ?? new Map<string, string>());
      if (space !== null) spaces.set(space, kept);
      if (value === null) kept.delete(key);
      else kept.set(key, value);
    }
  }
  next.reply("state_load", {
    app: Object.fromEntries(app),
    spaces: Object.fromEntries(
      [...spaces].map(([id, kept]) => [id, Object.fromEntries(kept)]),
    ),
  });
  return next;
}
