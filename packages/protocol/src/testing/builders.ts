import type {
  Catalog,
  Cell,
  Column,
  Context,
  ContextAccess,
  Plan,
  Row,
  Space,
} from "../generated";
import type { Pushed } from "./channel";

/** How a context is marked, as the catalog says it. */
export const ACCESS = {
  production: {
    mode: "read-only",
    source: { kind: "environment", environment: "production" },
    environment: "production",
    unlockedUntil: null,
  },
  staging: {
    mode: "guarded",
    source: { kind: "environment", environment: "staging" },
    environment: "staging",
    unlockedUntil: null,
  },
  development: {
    mode: "read-write",
    source: { kind: "environment", environment: "development" },
    environment: "development",
    unlockedUntil: null,
  },
  unmarked: {
    mode: "guarded",
    source: { kind: "unmarked" },
    environment: null,
    unlockedUntil: null,
  },
} as const satisfies Record<string, ContextAccess>;

/** A space of one context, named as it. */
export function space(
  name: string,
  contexts: readonly string[] = [name],
): Space {
  return { id: name, name, contexts: [...contexts] };
}

/** A context of the kubeconfig, a development one unless `rest` says otherwise. */
export function context(
  name: string,
  rest: Partial<Omit<Context, "name">> = {},
): Context {
  return {
    name,
    color: null,
    source: "~/.kube/config",
    server: `https://${name}.example:6443`,
    namespace: null,
    access: ACCESS.development,
    problem: null,
    ...rest,
  };
}

export function catalog(...contexts: readonly Context[]): Catalog {
  return { contexts: [...contexts], failures: [] };
}

/** The columns kube-apiserver sends for pods, as recorded in `crates/twigo-cache/tests/fixtures/pods-list.json`. */
export const POD_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Ready", kind: "string", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
  { name: "Restarts", kind: "string", priority: 0 },
  { name: "Age", kind: "age", priority: 0 },
  { name: "IP", kind: "string", priority: 1 },
  { name: "Node", kind: "string", priority: 1 },
  { name: "Nominated Node", kind: "string", priority: 1 },
  { name: "Readiness Gates", kind: "string", priority: 1 },
];

/** A row with the cells a list's columns give it, from a fixed time. */
export function row(
  id: string,
  cells: readonly Cell[],
  rest: Partial<Row> = {},
): Row {
  return {
    id,
    created: null,
    received: "2026-11-16T12:00:00.000Z",
    generated: null,
    cells: [...cells],
    ...rest,
  };
}

/** A pod's row under `POD_COLUMNS`, whose id is `context/namespace/name` as the core's are. */
export function podRow(
  name: string,
  rest: {
    context?: string;
    namespace?: string;
    ready?: string;
    status?: string;
    restarts?: string;
    node?: string;
  } = {},
): Row {
  const {
    context = "prod-eu",
    namespace = "payments",
    ready = "1/1",
    status = "Running",
    restarts = "0",
    node = "node-1",
  } = rest;
  return row(`${context}/${namespace}/${name}`, [
    name,
    ready,
    status,
    restarts,
    null,
    "10.0.0.1",
    node,
    "<none>",
    "<none>",
  ]);
}

/** A list's batch that says nothing but what `rest` names, as the fake takes it. */
export function listBatch(
  rest: Partial<Pushed<"list_subscribe">> = {},
): Pushed<"list_subscribe"> {
  return {
    total: 0,
    columns: null,
    window: null,
    upserts: [],
    status: { state: "ready" },
    counts: null,
    groups: null,
    metrics: null,
    ...rest,
  };
}

/** A list's first batch: its columns and every one of `rows`, from the first. */
export function firstBatch(
  columns: readonly Column[],
  rows: readonly Row[],
  rest: Partial<Pushed<"list_subscribe">> = {},
): Pushed<"list_subscribe"> {
  return listBatch({
    total: rows.length,
    columns: [...columns],
    window: { start: 0, ids: rows.map(({ id }) => id) },
    upserts: [...rows],
    ...rest,
  });
}

/** An object's batch that says nothing but what `rest` names. */
export function objectBatch(
  rest: Partial<Pushed<"object_open">> = {},
): Pushed<"object_open"> {
  return {
    status: { state: "ready" },
    exists: true,
    overview: null,
    manifest: null,
    events: null,
    related: null,
    usage: null,
    ...rest,
  };
}

/** A logs session's batch that says nothing but what `rest` names. */
export function logBatch(
  rest: Partial<Pushed<"logs_open">> = {},
): Pushed<"logs_open"> {
  return {
    status: { state: "ready" },
    pods: null,
    total: 0,
    window: null,
    matches: null,
    histogram: null,
    dropped: 0,
    arrived: 0,
    changes: 0,
    ...rest,
  };
}

/** An open release's batch of a release that exists and has no part but what `rest` names. */
export function releaseBatch(
  rest: Partial<Pushed<"helm_release_open">> = {},
): Pushed<"helm_release_open"> {
  return {
    status: { state: "ready" },
    exists: true,
    revision: null,
    latest: null,
    previous: null,
    problem: null,
    overview: null,
    notes: null,
    description: null,
    values: null,
    manifest: null,
    history: null,
    ...rest,
  };
}

/** A plan that asks to be confirmed, of `prod-eu`, whose words a test names. */
export function plan(rest: Partial<Plan> = {}): Plan {
  return {
    id: 1,
    context: { name: "prod-eu", environment: "production", mode: "read-write" },
    friction: { kind: "confirm" },
    question: "Delete pod web-1 from prod-eu?",
    confirm: "Delete pod",
    destructive: true,
    consequences: [],
    affected: [],
    commandLine: null,
    doing: "Deleting pod web-1",
    ...rest,
  };
}
