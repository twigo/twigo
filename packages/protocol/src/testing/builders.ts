import type {
  Attention,
  Catalog,
  Cause,
  Cell,
  Column,
  Context,
  ContextAccess,
  Extension,
  Extensions,
  KeybindingsFile,
  Plan,
  Row,
  RowHealth,
  Run,
  Settings,
  Space,
  UserFileText,
} from "../generated";
import type { Pushed } from "./channel";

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

export function unlocked(until: number): ContextAccess {
  return { ...ACCESS.production, mode: "guarded", unlockedUntil: until };
}

/** The settings the core sends while no file sets any, as the test that pins every key holds them. */
export function settings(rest: Partial<Settings> = {}): Settings {
  return {
    "workbench.colorTheme": "system",
    "list.flash": true,
    "terminal.usePolicyProxy": false,
    "forwards.onStart": "restore",
    ...rest,
  };
}

/** What `keybindings_watch` answers and sends while the file sets no rule. */
export function keybindingsFile(
  rest: Partial<KeybindingsFile> = {},
): KeybindingsFile {
  return { version: null, rules: [], problems: [], leftOut: 0, ...rest };
}

/** What `extensions_watch` answers and sends: none installed, or those given, and no store read. */
export function extensions(...installed: readonly Extension[]): Extensions {
  return {
    folder: "~/.config/twigo/extensions",
    installed: [...installed],
    offered: null,
  };
}

/** What `user_file_watch` answers and sends: a user file's text and its version, none of either while the file does not exist. */
export function userFileText(
  text: string | null,
  version = "v1",
): UserFileText {
  return { text, version: text === null ? null : version };
}

export function space(
  name: string,
  contexts: readonly string[] = [name],
): Space {
  return { id: name, name, contexts: [...contexts] };
}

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

/** The columns of a list of pods in several namespaces: kube-apiserver's (`crates/twigo-cache/tests/fixtures/pods-list.json`), with the Namespace the core puts after the name. */
export const POD_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Namespace", kind: "string", priority: 0 },
  { name: "Ready", kind: "string", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
  { name: "Restarts", kind: "string", priority: 0 },
  { name: "Age", kind: "age", priority: 0 },
  { name: "IP", kind: "string", priority: 1 },
  { name: "Node", kind: "string", priority: 1 },
  { name: "Nominated Node", kind: "string", priority: 1 },
  { name: "Readiness Gates", kind: "string", priority: 1 },
  { name: "Health", kind: "health", priority: 1 },
];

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
    pods: null,
    why: null,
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
    namespace,
    ready,
    status,
    restarts,
    null,
    "10.0.0.1",
    node,
    "<none>",
    "<none>",
    podHealth(status, ready),
  ]);
}

/** The health the core says of a pod of the Statuses the fixtures print. */
export function podHealth(status: string, ready: string): RowHealth {
  if (["Completed", "Succeeded", "ExitCode:0"].includes(status))
    return "finished";
  if (status === "Pending" || status === "ContainerCreating") return "pending";
  if (status !== "Running") return "failing";
  const [up, all] = ready.split("/");
  return up === all ? "healthy" : "pending";
}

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
    groups: [],
    runs: null,
    largest: null,
    metrics: null,
    ...rest,
  };
}

/** A run of `count` rows without a second line. */
export function rowRun(count: number): Run {
  return { of: "row", lined: false, count };
}

export function firstBatch(
  columns: readonly Column[],
  rows: readonly Row[],
  rest: Partial<Pushed<"list_subscribe">> = {},
): Pushed<"list_subscribe"> {
  return listBatch({
    total: rows.length,
    columns: [...columns],
    window: { start: 0, items: rows.map(({ id }) => id) },
    upserts: [...rows],
    runs: rows.length > 0 ? [rowRun(rows.length)] : [],
    ...rest,
  });
}

export function attention(rest: Partial<Attention> = {}): Attention {
  return {
    status: { state: "ready" },
    joined: { state: "read" },
    total: 0,
    causes: [],
    replaced: 0,
    changes: { state: "reading" },
    ...rest,
  };
}

export function cause(rest: Partial<Cause> = {}): Cause {
  const workload = rest.workload ?? {
    group: "apps",
    version: "v1",
    kind: "Deployment",
    namespace: "payments",
    name: "checkout-api",
  };
  return {
    workload,
    uid: `uid-${workload.group}/${workload.kind}/${workload.namespace ?? ""}/${workload.name}`,
    finding: {
      tone: "danger",
      title: "checkout-api can't start on revision 4",
      detail: [],
      message: null,
      logs: null,
    },
    failing: 2,
    pods: [],
    ...rest,
  };
}

export function attentionBatch(
  rest: Partial<Attention> = {},
): Pushed<"attention_open"> {
  return { attention: attention(rest) };
}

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
    history: null,
    ...rest,
  };
}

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
