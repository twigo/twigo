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

const NAMESPACES = ["auth", "checkout", "ledger", "payments", "search"];
const APPS = ["api", "worker", "web", "gateway", "indexer"];
const FAILING = ["CrashLoopBackOff", "ImagePullBackOff", "Error"];
const WAITING = ["Pending", "ContainerCreating"];

function statusAt(index: number): string {
  if (index % 10 === 3) return FAILING[Math.floor(index / 10) % 3] ?? "Error";
  if (index % 10 === 7) return WAITING[Math.floor(index / 10) % 2] ?? "Pending";
  return "Running";
}

/**
 * Pods of every namespace in name order, a tenth of them failing and a tenth
 * waiting, or all of `statuses` when those are given. Each is the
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
    return {
      ...podRow(name, {
        context,
        namespace,
        ready,
        status,
        restarts: status === "CrashLoopBackOff" ? "5" : "0",
      }),
      generated: name.length - suffix.length - hash.length - 2,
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

interface Kind {
  readonly columns: readonly Column[];
  readonly rows: (context: string) => Row[];
  readonly namespaced: boolean;
}

const KINDS: Readonly<Record<string, Kind>> = {
  pods: {
    columns: POD_COLUMNS,
    rows: (c) => pods(40, { context: c }),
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

/**
 * The first batch a list of the kinds above opens with: the kind's rows, those
 * of the namespaces the query names when it names any, and for all the pods
 * the counts by Status, which their list asks for once it is open. What the query's text, health,
 * sort and groups keep is the core's, and a test that depends on it pushes
 * the batch it means.
 */
export function listed(query: ListQuery): Pushed<"list_subscribe"> {
  const kind = KINDS[query.gvr.resource];
  if (!kind) return firstBatch(NAME_COLUMNS, []);
  const all = kind.rows(query.space);
  const narrowed =
    kind.namespaced && query.namespaces.length > 0
      ? all.filter(({ id }) => query.namespaces.includes(namespaceOf(id)))
      : all;
  const single = query.namespaces.length === 1;
  const column = kind.columns.findIndex(({ name }) => name === "Namespace");
  const columns =
    kind.namespaced && single
      ? kind.columns.filter(({ name }) => name !== "Namespace")
      : kind.columns;
  const rows =
    kind.namespaced && single && column >= 0
      ? narrowed.map((each) => ({
          ...each,
          cells: each.cells.filter((_, at) => at !== column),
        }))
      : narrowed;
  const everything =
    query.gvr.resource === "pods" && query.namespaces.length === 0;
  return firstBatch(columns, rows, {
    ...(everything && { total: POD_TOTAL }),
    ...(everything && { counts: [...POD_COUNTS] }),
  });
}

const RECORDED: Readonly<Record<string, keyof typeof OBJECTS>> = {
  pods: "pod",
  deployments: "deployment",
  nodes: "node",
  configmaps: "configmap",
  cronjobs: "cronjob",
};

/** The object a kind has recorded, under the name and namespace asked for. */
export function opened({
  object,
  parts,
}: RequestOf<"object_open">): Pushed<"object_open"> {
  const recorded = OBJECTS[RECORDED[object.gvr.resource] ?? "pod"];
  const manifest = JSON.parse(recorded.manifest) as {
    metadata: Record<string, unknown>;
  };
  manifest.metadata.name = object.name;
  if (object.namespace !== null) manifest.metadata.namespace = object.namespace;
  return objectBatch({
    overview: parts.overview ? recorded.overview : null,
    manifest: parts.manifest ? JSON.stringify(manifest) : null,
  });
}

/** The first rows of a list whose names hold the text, in any case. */
export function queried({ query, rows }: { query: ListQuery; rows: number }) {
  const { columns, upserts, status, parts } = listed(query);
  const text = (query.text ?? "").toLowerCase();
  const kept = upserts
    .filter(({ id }) => id.toLowerCase().includes(text))
    .slice(0, rows);
  return {
    total: kept.length,
    columns: columns ?? [],
    rows: kept,
    counts: null,
    status,
    parts: parts ?? { count: 1, unready: [], omitted: 0 },
  } satisfies ListedRows;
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
