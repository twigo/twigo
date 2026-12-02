import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  Context,
  ContextAuth,
  Field,
  KeyboardLayout,
  ListBatch,
  ListQuery,
  ObjectBatch,
  ObjectParts,
  OperationEvent,
  Overview,
  Row,
  Section,
} from "../generated";
import {
  Cluster,
  containerOf,
  deploymentOf,
  finishedAt,
  generatedAt,
  imageOf,
  podCells,
  restartCount,
  type Pod,
} from "./cluster";
import { POD_COUNT } from "./fixtures";
import { ListView } from "../list";
import {
  createFrames,
  createMockBackend,
  protect,
  type MockScenario,
} from "./testing";
import { deployments, KINDS, uid } from "./kinds";
import { finishedInit, MockObject } from "./objects";
import { natural } from "./query";
import { fieldText } from "./sections";

function query(rest: Partial<ListQuery> = {}): ListQuery {
  return {
    space: "prod-eu",
    gvr: { group: "", version: "v1", resource: "pods" },
    namespaced: true,
    namespaces: [],
    labelSelector: null,
    fieldSelector: null,
    owners: null,
    text: null,
    columns: null,
    sort: null,
    countBy: null,
    groupBy: null,
    values: null,
    ...rest,
  };
}

async function open(
  scenario: MockScenario,
  q: ListQuery = query(),
  backend = createMockBackend(scenario),
) {
  const batches: ListBatch[] = [];
  const pending = backend.subscribe("list_subscribe", q, (b) =>
    batches.push(b),
  );
  await vi.advanceTimersByTimeAsync(0);
  const id = await pending;
  const windowed = backend.invoke("list_set_window", {
    id,
    start: 0,
    end: 0,
    metrics: false,
  });
  await vi.advanceTimersByTimeAsync(50);
  await windowed;
  const ack = async () => {
    const latest = last(batches);
    if (!latest) return;
    const done = backend.invoke("list_ack", { id, seq: latest.seq });
    await vi.advanceTimersByTimeAsync(0);
    await done;
  };
  const window = async (start: number, end: number) => {
    const done = backend.invoke("list_set_window", {
      id,
      start,
      end,
      metrics: false,
    });
    await vi.advanceTimersByTimeAsync(0);
    await done;
  };
  return { backend, batches, id, ack, window };
}

function last<T>(items: readonly T[]): T | undefined {
  return items[items.length - 1];
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

test("lists the spaces, and the catalog colours their contexts", async () => {
  const backend = createMockBackend();
  const spaces = backend.invoke("spaces_list", null);
  const contexts = backend.subscribe("contexts_watch", null, () => undefined);
  await vi.advanceTimersByTimeAsync(0);
  const colors = new Map(
    (await contexts).contexts.map((c) => [c.name, c.color]),
  );
  expect(
    (await spaces).map((s) => [s.id, colors.get(s.contexts[0] ?? "")]),
  ).toEqual([
    ["prod-eu", "red"],
    ["staging", "orange"],
    ["dev", "green"],
  ]);
});

test("no problem of Twigo's own files is listed, but under the problems scenario the state set aside and the audit log off", async () => {
  const none = createMockBackend().subscribe(
    "problems_watch",
    null,
    () => undefined,
  );
  await vi.advanceTimersByTimeAsync(0);
  expect(await none).toEqual([]);

  const listed = createMockBackend("problems").subscribe(
    "problems_watch",
    null,
    () => undefined,
  );
  await vi.advanceTimersByTimeAsync(0);
  expect((await listed).map((problem) => problem.code)).toEqual([
    "state.set-aside",
    "audit.off",
  ]);
});

test("under protectionUnreadable the person's protection file is listed, none of their choices holds, every context is read-only and no change of protection plans", async () => {
  const backend = createMockBackend("protectionUnreadable");
  const listed = backend.subscribe("problems_watch", null, () => undefined);
  await vi.advanceTimersByTimeAsync(0);
  expect((await listed).map((problem) => problem.code)).toEqual([
    "protection.unreadable",
  ]);
  const watched = backend.subscribe("contexts_watch", null, () => undefined);
  await vi.advanceTimersByTimeAsync(0);
  for (const { access } of (await watched).contexts) {
    expect(access.mode).toBe("read-only");
    expect(access.source.kind).toBe("protectionUnreadable");
  }
  expect(
    Object.fromEntries(
      (await watched).contexts.map(({ name, access }) => [
        name,
        access.environment,
      ]),
    ),
  ).toEqual({
    "prod-eu": "production",
    staging: "staging",
    dev: null,
    qa: null,
    analytics: null,
    "kind-local": null,
  });
  for (const request of [
    { action: "setMode", context: "dev", mode: "read-write" },
    { action: "setEnvironment", context: "dev", environment: "local" },
    { action: "unlock", context: "prod-eu" },
  ] as const) {
    const refused = backend
      .invoke("command_plan", request)
      .catch((error: unknown) => error);
    await vi.advanceTimersByTimeAsync(0);
    expect(await refused).toMatchObject({ code: "protection.unreadable" });
  }
});

test("under protectionUnreadable a start over plans and runs as Rust's does: the contexts read their kubeconfig's types, take changes again and the problem leaves the list", async () => {
  const backend = createMockBackend("protectionUnreadable");
  const problems: string[][] = [];
  const listed = backend.subscribe("problems_watch", null, (next) =>
    problems.push(next.map(({ code }) => code)),
  );
  let contexts: Context[] = [];
  const watched = backend.subscribe("contexts_watch", null, (next) => {
    contexts = next.contexts;
  });
  await vi.advanceTimersByTimeAsync(0);
  await Promise.all([listed, watched]);

  const planned = backend.invoke("command_plan", { action: "startOver" });
  await vi.advanceTimersByTimeAsync(0);
  const plan = await planned;
  expect(plan).toMatchObject({
    context: null,
    friction: { kind: "typed", text: "protection.json" },
    commandLine: null,
    confirm: "Start Over",
  });
  expect(plan.consequences[0]).toContain("protection.json.unreadable");
  const events: OperationEvent[] = [];
  const ran = backend.subscribe(
    "command_execute",
    { plan: plan.id, typed: "protection.json" },
    (event) => events.push(event),
  );
  await vi.advanceTimersByTimeAsync(0);
  await ran;
  await vi.advanceTimersByTimeAsync(2000);
  expect(events).toEqual([
    {
      state: "done",
      text: "Started over without the modes and types you set",
      undoUntil: null,
    },
  ]);
  expect(problems).toEqual([[]]);
  expect(
    Object.fromEntries(
      contexts.map(({ name, access }) => [
        name,
        [access.mode, access.source.kind, access.environment],
      ]),
    ),
  ).toEqual({
    "prod-eu": ["read-only", "environment", "production"],
    staging: ["guarded", "environment", "staging"],
    dev: ["guarded", "unmarked", null],
    qa: ["guarded", "unmarked", null],
    analytics: ["read-only", "kubeconfig", null],
    "kind-local": ["guarded", "unmarked", null],
  });

  const changed = backend.invoke("command_plan", {
    action: "setMode",
    context: "dev",
    mode: "read-write",
  });
  await vi.advanceTimersByTimeAsync(0);
  expect(await changed).toMatchObject({
    context: { name: "dev", mode: "guarded" },
  });
  const again = backend
    .invoke("command_plan", { action: "startOver" })
    .catch((error: unknown) => error);
  await vi.advanceTimersByTimeAsync(0);
  expect(await again).toMatchObject({ code: "protection.readable" });
});

test("under protectionRestored the person restored the file by hand, so a start over is refused as Rust refuses it and every context stays read-only", async () => {
  const backend = createMockBackend("protectionRestored");
  const watched = backend.subscribe("contexts_watch", null, () => undefined);
  await vi.advanceTimersByTimeAsync(0);
  const refused = backend
    .invoke("command_plan", { action: "startOver" })
    .catch((error: unknown) => error);
  await vi.advanceTimersByTimeAsync(0);
  expect(await refused).toMatchObject({ code: "protection.restored" });
  for (const { access } of (await watched).contexts) {
    expect(access.source.kind).toBe("protectionUnreadable");
  }
});

test("under protectionRemoved the person removed the file by hand, so a start over moves nothing, runs as Rust's does and the problem leaves the list", async () => {
  const backend = createMockBackend("protectionRemoved");
  const problems: string[][] = [];
  const listed = backend.subscribe("problems_watch", null, (next) =>
    problems.push(next.map(({ code }) => code)),
  );
  let contexts: Context[] = [];
  const watched = backend.subscribe("contexts_watch", null, (next) => {
    contexts = next.contexts;
  });
  await vi.advanceTimersByTimeAsync(0);
  expect(await listed).toHaveLength(1);
  await watched;

  const planned = backend.invoke("command_plan", { action: "startOver" });
  await vi.advanceTimersByTimeAsync(0);
  const plan = await planned;
  expect(plan.consequences[0]).toContain("is gone");
  expect(plan.consequences.join(" ")).not.toContain(".unreadable");
  const events: OperationEvent[] = [];
  const ran = backend.subscribe(
    "command_execute",
    { plan: plan.id, typed: "protection.json" },
    (event) => events.push(event),
  );
  await vi.advanceTimersByTimeAsync(0);
  await ran;
  await vi.advanceTimersByTimeAsync(2000);
  expect(events).toMatchObject([{ state: "done" }]);
  expect(problems).toEqual([[]]);
  expect(contexts.find(({ name }) => name === "dev")?.access.source).toEqual({
    kind: "unmarked",
  });
});

test("under problemsCleared the state cannot be saved until a save works, and a later save fails again", async () => {
  const sent: string[][] = [];
  const listed = createMockBackend("problemsCleared").subscribe(
    "problems_watch",
    null,
    (next) => sent.push(next.map(({ code }) => code)),
  );
  await vi.advanceTimersByTimeAsync(0);
  expect((await listed).map(({ code }) => code)).toEqual([
    "state.unsaved",
    "audit.off",
  ]);
  expect(sent).toEqual([]);
  await vi.advanceTimersByTimeAsync(8000);
  expect(sent).toEqual([["audit.off"]]);
  await vi.advanceTimersByTimeAsync(8000);
  expect(sent).toEqual([["audit.off"], ["state.unsaved", "audit.off"]]);
});

test("a context's mode follows the strictest of its locks, a choice over them, and an unlock that ends by itself, and a context nothing marks is unmarked", async () => {
  const backend = createMockBackend();
  const seen: Context[][] = [];
  const first = backend
    .subscribe("contexts_watch", null, (next) => seen.push(next.contexts))
    .then((catalog) => catalog.contexts);
  await vi.advanceTimersByTimeAsync(0);
  const access = (contexts: Context[] | undefined, name: string) =>
    contexts?.find((context) => context.name === name)?.access;
  const latest = () => seen[seen.length - 1];
  const change = async (request: Parameters<typeof protect>[1]) => {
    return protect(backend, request, () => vi.advanceTimersByTimeAsync(1));
  };

  expect(access(await first, "prod-eu")?.mode).toBe("read-only");
  expect(access(await first, "staging")?.mode).toBe("guarded");
  expect(access(await first, "dev")?.mode).toBe("read-write");
  expect(access(await first, "qa")).toEqual({
    mode: "guarded",
    source: { kind: "unmarked" },
    environment: null,
    unlockedUntil: null,
  });
  expect(access(await first, "analytics")).toEqual({
    mode: "read-write",
    source: {
      kind: "user",
      overrides: { mode: "read-only", source: { kind: "kubeconfig" } },
    },
    environment: null,
    unlockedUntil: null,
  });

  await change({ action: "unlock", context: "prod-eu" });
  const unlocked = access(latest(), "prod-eu");
  expect(unlocked?.mode).toBe("guarded");
  expect(unlocked?.source).toEqual({
    kind: "environment",
    environment: "production",
  });
  expect(unlocked?.unlockedUntil).toBe(Date.now() + 15 * 60 * 1000);

  await vi.advanceTimersByTimeAsync(15 * 60 * 1000 + 1);
  expect(access(latest(), "prod-eu")?.mode).toBe("read-only");
  expect(access(latest(), "prod-eu")?.unlockedUntil).toBeNull();

  await change({ action: "setMode", context: "qa", mode: "read-only" });
  expect(access(latest(), "qa")?.source).toEqual({
    kind: "user",
    overrides: null,
  });
  await change({
    action: "setEnvironment",
    context: "dev",
    environment: "production",
  });
  expect(access(latest(), "dev")?.mode).toBe("read-only");
  await change({ action: "setEnvironment", context: "dev", environment: null });
  expect(access(latest(), "dev")).toMatchObject({
    mode: "guarded",
    source: { kind: "unmarked" },
    environment: null,
  });

  await change({
    action: "setMode",
    context: "analytics",
    mode: "read-only",
  });
  expect(access(latest(), "analytics")?.source).toEqual({
    kind: "user",
    overrides: null,
  });
  await change({ action: "setMode", context: "analytics", mode: null });
  expect(access(latest(), "analytics")).toMatchObject({
    mode: "read-only",
    source: { kind: "kubeconfig" },
  });

  await change({ action: "unlock", context: "prod-eu" });
  await change({
    action: "setEnvironment",
    context: "prod-eu",
    environment: "local",
  });
  await change({
    action: "setEnvironment",
    context: "prod-eu",
    environment: "production",
  });
  expect(access(latest(), "prod-eu")?.mode).toBe("read-only");
  expect(access(latest(), "prod-eu")?.unlockedUntil).toBeNull();

  const refused = expect(
    backend.invoke("command_plan", { action: "unlock", context: "staging" }),
  ).rejects.toMatchObject({ code: "policy.not-locked" });
  const unlisted = expect(
    backend.invoke("command_plan", {
      action: "setMode",
      context: "ghost",
      mode: "guarded",
    }),
  ).rejects.toMatchObject({ code: "context.not-listed" });
  await vi.advanceTimersByTimeAsync(0);
  await refused;
  await unlisted;
});

test("an admin's policy file holds its contexts and leaves the others", async () => {
  const backend = createMockBackend("policyFile");
  const first = backend.subscribe("contexts_watch", null, () => undefined);
  await vi.advanceTimersByTimeAsync(0);
  const prod = (await first).contexts.find(
    (context) => context.name === "prod-eu",
  );
  expect(prod?.access.source.kind).toBe("policyFile");

  const refused = [
    backend.invoke("command_plan", {
      action: "setMode",
      context: "prod-eu",
      mode: "read-write",
    }),
    backend.invoke("command_plan", { action: "unlock", context: "prod-eu" }),
  ];
  const settled = Promise.allSettled(refused);
  await vi.advanceTimersByTimeAsync(0);
  for (const answer of await settled) {
    expect(answer).toMatchObject({
      status: "rejected",
      reason: { kind: "permissions" },
    });
  }
  await protect(
    backend,
    { action: "setMode", context: "dev", mode: "guarded" },
    () => vi.advanceTimersByTimeAsync(1),
  );
});

test("answers with the chosen keyboard layout, US by default, and never changes it", async () => {
  const typed = async (backend: ReturnType<typeof createMockBackend>) => {
    const changes: KeyboardLayout[] = [];
    const layout = backend.subscribe("keyboard_layout_watch", null, (l) =>
      changes.push(l),
    );
    await vi.advanceTimersByTimeAsync(5000);
    return { keyQ: (await layout).keys.KeyQ?.value, changes };
  };
  expect(await typed(createMockBackend())).toEqual({ keyQ: "q", changes: [] });
  expect(await typed(createMockBackend("live", "french"))).toEqual({
    keyQ: "a",
    changes: [],
  });
});

test("a live subscription connects, syncs and becomes ready with 5k pods; the next one starts ready", async () => {
  const sub = await open("live");
  await sub.window(0, 40);
  const states: string[] = [];
  for (let ms = 0; ms < 1500; ms += 50) {
    await vi.advanceTimersByTimeAsync(50);
    const latest = last(sub.batches);
    if (latest && last(states) !== latest.status.state) {
      states.push(latest.status.state);
    }
    await sub.ack();
  }
  expect(states).toEqual(["connecting", "syncing", "ready"]);
  const ready = last(sub.batches);
  expect(ready?.total).toBe(5000);

  const batches: ListBatch[] = [];
  const again = sub.backend.subscribe("list_subscribe", query(), (b) =>
    batches.push(b),
  );
  await vi.advanceTimersByTimeAsync(0);
  const id = await again;
  const windowed = sub.backend.invoke("list_set_window", {
    id,
    start: 0,
    end: 40,
    metrics: false,
  });
  await vi.advanceTimersByTimeAsync(50);
  await windowed;
  expect(batches[0]?.status.state).toBe("ready");
});

test("no batch follows until the previous one is acknowledged, and the next carries the latest state", async () => {
  const sub = await open("ready");
  await vi.advanceTimersByTimeAsync(100);
  expect(sub.batches.map((b) => b.seq)).toEqual([1]);

  await sub.window(0, 10);
  await sub.window(20, 30);
  await vi.advanceTimersByTimeAsync(500);
  expect(sub.batches.map((b) => b.seq)).toEqual([1]);

  await sub.ack();
  await vi.advanceTimersByTimeAsync(50);
  expect(sub.batches.map((b) => b.seq)).toEqual([1, 2]);
  const second = sub.batches[1];
  expect(second?.window?.start).toBe(20);
  expect(second?.window?.ids).toHaveLength(10);
  expect(second?.upserts).toHaveLength(10);
});

test("nothing goes before the first window, as in Rust", async () => {
  const backend = createMockBackend("ready");
  const batches: ListBatch[] = [];
  const pending = backend.subscribe("list_subscribe", query(), (b) =>
    batches.push(b),
  );
  await vi.advanceTimersByTimeAsync(0);
  const id = await pending;
  await vi.advanceTimersByTimeAsync(500);
  expect(batches).toEqual([]);
  const windowed = backend.invoke("list_set_window", {
    id,
    start: 0,
    end: 5,
    metrics: false,
  });
  await vi.advanceTimersByTimeAsync(10);
  await windowed;
  expect(batches[0]?.window?.ids).toHaveLength(5);
});

test("a window that moves past the end sends its start, though its rows stay none", async () => {
  const { batches, ack, window } = await open(
    "ready",
    query({ text: "no-such-pod" }),
  );
  await ack();
  await window(10, 20);
  await vi.advanceTimersByTimeAsync(10);
  expect(last(batches)?.window).toEqual({ start: 10, ids: [] });
  await ack();
  await window(20, 30);
  await vi.advanceTimersByTimeAsync(10);
  expect(last(batches)?.window).toEqual({ start: 20, ids: [] });
});

test("an ack with no moved window leaves the changes for the next tick", async () => {
  const sub = await open("live");
  await sub.window(0, 40);
  for (let ms = 0; ms < 1500; ms += 50) {
    await vi.advanceTimersByTimeAsync(50);
    await sub.ack();
  }
  const ready = last(sub.batches)?.seq ?? 0;
  for (let ms = 0; ms < 2000 && last(sub.batches)?.seq === ready; ms += 50) {
    await vi.advanceTimersByTimeAsync(50);
  }
  const waiting = last(sub.batches)?.seq;
  expect(waiting, "a change it does not ack").toBe(ready + 1);
  await vi.advanceTimersByTimeAsync(1100);
  expect(last(sub.batches)?.seq, "it waits for the ack").toBe(waiting);
  await sub.ack();
  await vi.advanceTimersByTimeAsync(1);
  expect(last(sub.batches)?.seq, "nothing before the tick").toBe(waiting);
  await vi.advanceTimersByTimeAsync(60);
  expect(last(sub.batches)?.seq, "the churn on the tick").toBe(ready + 2);
});

test("a window that moves while a batch waits goes out with the ack", async () => {
  const { batches, ack, window } = await open("ready");
  await window(0, 5);
  const before = last(batches)?.seq;
  await window(5, 10);
  await vi.advanceTimersByTimeAsync(1);
  expect(last(batches)?.seq, "it waits for the ack").toBe(before);
  await ack();
  await vi.advanceTimersByTimeAsync(1);
  expect(last(batches)?.window?.start, "with the ack, not the tick").toBe(5);
});

test("a window change flushes at once, without waiting for the next tick", async () => {
  const sub = await open("ready");
  await sub.ack();
  await sub.window(100, 140);
  await vi.advanceTimersByTimeAsync(1);
  expect(sub.batches.map((b) => b.seq)).toEqual([1, 2]);
  expect(sub.batches[1]?.window?.start).toBe(100);
});

type Shape = Pick<
  ListQuery,
  "text" | "columns" | "sort" | "countBy" | "groupBy" | "values"
>;

const PLAIN: Shape = {
  text: null,
  columns: null,
  sort: null,
  countBy: null,
  groupBy: null,
  values: null,
};

async function viewed(
  sub: Awaited<ReturnType<typeof open>>,
  view: number,
  shape: Shape,
) {
  const done = sub.backend.invoke("list_set_view", {
    id: sub.id,
    view,
    ...shape,
  });
  await vi.advanceTimersByTimeAsync(0);
  return done;
}

function held(batches: readonly ListBatch[]) {
  const rows = new Map<string, Row>();
  let ids: readonly string[] = [];
  let counts: ListBatch["counts"] = null;
  let groups: ListBatch["groups"] = null;
  for (const batch of batches) {
    ids = batch.window?.ids ?? ids;
    for (const row of batch.upserts) rows.set(row.id, row);
    counts = batch.counts ?? counts;
    groups = batch.groups ?? groups;
  }
  const shown = ids.map((id) => rows.get(id)?.cells);
  return { total: last(batches)?.total, ids, shown, counts, groups };
}

async function windowed(scenario: MockScenario, q: ListQuery = query()) {
  const sub = await open(scenario, q);
  await sub.window(0, 20);
  for (let round = 0; round < 3; round++) {
    await vi.advanceTimersByTimeAsync(100);
    await sub.ack();
  }
  return sub;
}

test("a view changed in place has the rows a list opened with it has, and its first batch names the view", async () => {
  const shapes: [string, Partial<Shape>][] = [
    ["a sort", { sort: { column: "Name", descending: true } }],
    ["a text", { text: "CrashLoopBackOff" }],
    ["a text over Namespace", { text: "kube-system" }],
    ["a count", { countBy: "Status" }],
    [
      "a grouping with a collapsed group",
      {
        groupBy: { column: "Status", collapsed: ["Running"] },
        countBy: "Status",
      },
    ],
    [
      "values",
      { countBy: "Status", values: { column: "Status", values: ["Error"] } },
    ],
    [
      "a text over a column the choices hide",
      { text: "kube-system", columns: { Namespace: false } },
    ],
  ];
  for (const [what, change] of shapes) {
    const shape = { ...PLAIN, ...change };
    const expected = held((await windowed("ready", query(shape))).batches);
    const sub = await windowed("ready");
    const before = sub.batches.length;
    await viewed(sub, 1, shape);
    await vi.advanceTimersByTimeAsync(1);
    const answer = sub.batches[before];
    expect(answer?.view, what).toBe(1);
    expect(sub.batches.length, `${what}: one batch`).toBe(before + 1);
    expect(answer?.columns, `${what}: the columns stay`).toBeNull();
    expect(held(sub.batches), what).toEqual(expected);
    expect(expected.total === 0, `${what}: ${String(expected.total)}`).toBe(
      change.columns !== undefined,
    );
  }
});

test("a view change flushes at once, and one that changes nothing still answers with its number", async () => {
  const sub = await windowed("ready");
  const before = last(sub.batches);
  expect(before?.view).toBe(0);
  await viewed(sub, 1, PLAIN);
  await vi.advanceTimersByTimeAsync(1);
  const answer = last(sub.batches);
  expect(answer?.seq).toBe((before?.seq ?? 0) + 1);
  expect(answer?.view).toBe(1);
  expect(answer?.window).toBeNull();
  expect(answer?.upserts).toEqual([]);
});

test("view changes that come while a batch waits go out with the ack, as one that names the last", async () => {
  const sub = await open("ready");
  await sub.window(0, 5);
  await vi.advanceTimersByTimeAsync(100);
  const waiting = last(sub.batches)?.seq;
  await viewed(sub, 1, { ...PLAIN, text: "payments" });
  await viewed(sub, 2, {
    ...PLAIN,
    sort: { column: "Name", descending: true },
  });
  await vi.advanceTimersByTimeAsync(500);
  expect(last(sub.batches)?.seq, "it waits for the ack").toBe(waiting);
  await sub.ack();
  await vi.advanceTimersByTimeAsync(1);
  expect(last(sub.batches)?.seq).toBe((waiting ?? 0) + 1);
  expect(last(sub.batches)?.view).toBe(2);
  expect(last(sub.batches)?.total, "the first change was never sent").toBe(
    POD_COUNT["prod-eu"],
  );
});

test("a text that does not parse is refused and the view stays as it was", async () => {
  const sub = await windowed("ready");
  const seq = last(sub.batches)?.seq;
  const refused = expect(
    sub.backend.invoke("list_set_view", {
      id: sub.id,
      view: 1,
      ...PLAIN,
      text: "/(/",
    }),
  ).rejects.toMatchObject({ code: "filter.invalid-regex" });
  await vi.advanceTimersByTimeAsync(0);
  await refused;
  await vi.advanceTimersByTimeAsync(200);
  expect(last(sub.batches)?.seq, "no batch for it").toBe(seq);
  await viewed(sub, 2, { ...PLAIN, text: "/^web/" });
  await vi.advanceTimersByTimeAsync(1);
  expect(last(sub.batches)?.view).toBe(2);
});

test("a list of Helm releases changes its view in place as any list", async () => {
  const backend = createMockBackend("ready");
  const batches: ListBatch[] = [];
  const pending = backend.subscribe(
    "helm_list_subscribe",
    { space: "prod-eu", namespaces: [], ...PLAIN },
    (b) => batches.push(b),
  );
  await vi.advanceTimersByTimeAsync(0);
  const id = await pending;
  const windowed = backend.invoke("list_set_window", {
    id,
    start: 0,
    end: 50,
    metrics: false,
  });
  await vi.advanceTimersByTimeAsync(50);
  await windowed;
  const total = last(batches)?.total ?? 0;
  expect(total).toBeGreaterThan(1);
  const acked = backend.invoke("list_ack", {
    id,
    seq: last(batches)?.seq ?? 0,
  });
  await vi.advanceTimersByTimeAsync(0);
  await acked;
  const changed = backend.invoke("list_set_view", {
    id,
    view: 1,
    ...PLAIN,
    text: "alpha",
  });
  await vi.advanceTimersByTimeAsync(1);
  await changed;
  expect(last(batches)?.view).toBe(1);
  expect(last(batches)?.total).toBeLessThan(total);
});

test("with a rate, a live list changes that many pods a second and no more", async () => {
  const backend = createMockBackend("live", "us", 100);
  const batches: ListBatch[] = [];
  const pending = backend.subscribe(
    "list_subscribe",
    query({ space: "staging" }),
    (b) => batches.push(b),
  );
  await vi.advanceTimersByTimeAsync(0);
  const id = await pending;
  const ack = async () => {
    const latest = last(batches);
    if (latest) await call(backend.invoke("list_ack", { id, seq: latest.seq }));
  };
  await call(
    backend.invoke("list_set_window", {
      id,
      start: 0,
      end: 800,
      metrics: false,
    }),
  );
  for (let ms = 0; ms < 2000; ms += 50) {
    await ack();
    await vi.advanceTimersByTimeAsync(50);
  }
  await ack();
  const from = batches.length;
  for (let ms = 0; ms < 2000; ms += 50) {
    await vi.advanceTimersByTimeAsync(50);
    await ack();
  }
  const changed = batches.slice(from).flatMap((b) => b.upserts);
  expect(changed.length).toBeGreaterThanOrEqual(190);
  expect(changed.length).toBeLessThanOrEqual(210);
  expect(last(batches)?.total).toBe(800);
});

test("a live list of events sends a row again only when its event repeated", async () => {
  const sub = await open(
    "live",
    query({
      gvr: { group: "", version: "v1", resource: "events" },
      sort: { column: "Last Seen", descending: false },
    }),
  );
  await sub.window(0, 50);
  for (let ms = 0; ms < 1500; ms += 50) {
    await vi.advanceTimersByTimeAsync(50);
    await sub.ack();
  }
  const from = sub.batches.length;
  for (let second = 0; second < 10; second++) {
    await vi.advanceTimersByTimeAsync(1000);
    await sub.ack();
  }
  const names = sub.batches
    .find((batch) => batch.columns?.length)
    ?.columns?.map((column) => column.name);
  const count = names?.indexOf("Count") ?? -1;
  expect(count).toBeGreaterThan(-1);
  const counted = new Map<string, unknown>();
  const unrepeated: string[] = [];
  sub.batches.forEach((batch, at) => {
    for (const row of batch.upserts) {
      if (at >= from && counted.get(row.id) === row.cells[count])
        unrepeated.push(row.id);
      counted.set(row.id, row.cells[count]);
    }
  });
  expect(counted.size).toBeGreaterThanOrEqual(50);
  expect(unrepeated).toEqual([]);
});

test("rows come sorted by the query's column, and the first batch carries the columns", async () => {
  const sub = await open(
    "ready",
    query({ sort: { column: "Name", descending: true } }),
  );
  await sub.window(0, 50);
  await sub.ack();
  await vi.advanceTimersByTimeAsync(50);
  const names = last(sub.batches)?.upserts.map((r) => String(r.cells[0]));
  expect(names).toHaveLength(50);
  expect(names).toEqual([...(names ?? [])].sort((a, b) => natural(b, a)));
  expect(sub.batches[0]?.columns?.map((c) => c.name)).toEqual([
    "Name",
    "Namespace",
    "Ready",
    "Status",
    "Restarts",
    "CPU",
    "Memory",
    "Age",
    "IP",
    "Node",
    "Nominated Node",
    "Readiness Gates",
  ]);
});

test("one namespace drops the Namespace column", async () => {
  const one = await open("ready", query({ namespaces: ["payments"] }));
  expect(one.batches[0]?.columns?.some((c) => c.name === "Namespace")).toBe(
    false,
  );
});

test("text filters match and negate", async () => {
  const hit = await open("ready", query({ text: "CrashLoopBackOff" }));
  const miss = await open("ready", query({ text: "!CrashLoopBackOff" }));
  const total = (hit.batches[0]?.total ?? 0) + (miss.batches[0]?.total ?? 0);
  expect(hit.batches[0]?.total).toBeGreaterThan(0);
  expect(total).toBe(5000);
});

test("columns come once a list knows them, from its first page, and an empty list before, as in Rust", async () => {
  for (const [scenario, known] of [
    ["queued", false],
    ["connecting", false],
    ["forbidden", false],
    ["syncing", true],
    ["ready", true],
  ] as const) {
    const sub = await open(scenario);
    expect(
      sub.batches[0]?.columns?.map((column) => column.name),
      `${scenario} knows its columns`,
    ).toEqual(known ? expect.arrayContaining(["Name"]) : []);
  }
});

test("pinned states keep or drop rows as Rust does", async () => {
  for (const [scenario, total] of [
    ["relisting", 5000],
    ["stale", 5000],
    ["forbidden", 0],
    ["syncing", 0],
  ] as const) {
    const sub = await open(scenario);
    expect(sub.batches[0]?.status.state).toBe(scenario);
    expect(sub.batches[0]?.total).toBe(total);
  }
});

test("a list whose cluster does not answer carries the failure that keeps it waiting, and an object opened under it has none of its parts", async () => {
  for (const [scenario, state, code] of [
    ["connectRefused", "connecting", "connect.refused"],
    ["connectCertificate", "connecting", "connect.certificate"],
    ["connectLost", "stale", "connect.lost"],
  ] as const) {
    const status = (await open(scenario)).batches[0]?.status;
    expect(status, scenario).toMatchObject({ state, cause: { code } });
  }
  const refused = (await open("serverRefuses")).batches[0]?.status;
  expect(refused).toMatchObject({
    state: "error",
    error: {
      code: "server.invalid",
      kind: "invalidInput",
      server: { reason: "Invalid" },
    },
  });
  expect(
    refused?.state === "error" && refused.error.server?.causes.length,
  ).toBeGreaterThan(0);

  const backend = createMockBackend("connectRefused");
  const objects: ObjectBatch[] = [];
  const pending = backend.subscribe(
    "object_open",
    {
      object: {
        space: "prod-eu",
        gvr: { group: "", version: "v1", resource: "pods" },
        namespaced: true,
        namespace: "default",
        name: "web",
      },
      parts: { ...OVERVIEW, overview: true, manifest: true },
    },
    (batch) => objects.push(batch),
  );
  await vi.advanceTimersByTimeAsync(10);
  await pending;
  expect(objects[0]).toMatchObject({
    status: { state: "connecting", cause: { code: "connect.refused" } },
    exists: false,
    overview: null,
    manifest: null,
  });
});

test("a list that ended on an internal error says so, and under discoveryFails each space's discovery fails for its own reason", async () => {
  const panicked = await open("listPanicked");
  expect(panicked.batches[0]?.status).toMatchObject({
    state: "error",
    error: { code: "internal.panic" },
  });

  const backend = createMockBackend("discoveryFails");
  const found: Record<string, unknown> = {};
  for (const space of ["prod-eu", "staging", "dev"]) {
    const opened = backend.invoke("space_open", space);
    await vi.advanceTimersByTimeAsync(0);
    await opened;
    const watching = backend.subscribe("resources_watch", space, (message) => {
      found[space] = message;
    });
    await vi.advanceTimersByTimeAsync(0);
    await watching;
  }
  const listed = createMockBackend("listFails");
  const dev = listed.invoke("space_open", "dev");
  await vi.advanceTimersByTimeAsync(0);
  await dev;
  const failing = await open("listFails", query({ space: "dev" }), listed);
  expect(failing.batches[0]?.status).toMatchObject({
    state: "error",
    error: { code: "credentials.plugin-failed" },
  });
  expect(
    Object.values(found).map((message) =>
      JSON.stringify(
        (message as { error?: { code: string } }).error?.code ?? "ready",
      ),
    ),
  ).toEqual([
    '"connect.refused"',
    '"context.missing-user"',
    '"credentials.plugin-failed"',
  ]);
});

test("the catalog names the kubeconfig files it could not read, and the context whose entry names no user", async () => {
  const catalogs = async (scenario: MockScenario) => {
    const backend = createMockBackend(scenario);
    const pending = backend.subscribe("contexts_watch", null, () => undefined);
    await vi.advanceTimersByTimeAsync(0);
    return pending;
  };
  const broken = await catalogs("kubeconfigFailures");
  expect(broken.failures.map(({ error }) => error.code)).toEqual([
    "kubeconfig.unparsable",
    "kubeconfig.unreadable",
  ]);
  expect(broken.failures.every(({ source }) => source.startsWith("~/"))).toBe(
    true,
  );
  expect(
    broken.contexts.flatMap(({ problem }) => (problem ? [problem.code] : [])),
  ).toEqual(["context.missing-user"]);
  expect(broken.contexts.length).toBeGreaterThan(0);

  const none = await catalogs("kubeconfigAllFailed");
  expect(none.contexts).toEqual([]);
  expect(none.failures).toHaveLength(2);
  expect((await catalogs("live")).failures).toEqual([]);
});

test("a context whose user no file defines is refused its lists as a request with no credentials is", async () => {
  const backend = createMockBackend("kubeconfigFailures");
  const opened = backend.invoke("space_open", "orphan");
  await vi.advanceTimersByTimeAsync(0);
  await opened;
  const refused = await open(
    "kubeconfigFailures",
    query({
      space: "orphan",
      gvr: { group: "", version: "v1", resource: "nodes" },
      namespaced: false,
    }),
    backend,
  );
  expect(refused.batches[0]?.status).toEqual({ state: "unauthorized" });
});

test("a forbidden list names its resource; live, prod-eu may not list nodes, staging may", async () => {
  const nodes = {
    gvr: { group: "", version: "v1", resource: "nodes" },
    namespaced: false,
  };
  const pinned = await open("forbidden", query(nodes));
  expect(pinned.batches[0]?.status).toEqual({
    state: "forbidden",
    verb: "list",
    resource: "nodes",
  });
  const prod = await open("live", query(nodes));
  expect(prod.batches[0]?.status.state).toBe("forbidden");
  const staging = await open("live", query({ ...nodes, space: "staging" }));
  const latest = last(await settled(staging));
  expect(latest?.status.state).toBe("ready");
  expect(latest?.total).toBe(40);
});

async function settled(sub: Awaited<ReturnType<typeof open>>) {
  await sub.window(0, 5000);
  for (let ms = 0; ms < 1500; ms += 50) {
    await sub.ack();
    await vi.advanceTimersByTimeAsync(50);
  }
  return sub.batches;
}

const namespaced = (namespaces: string[]) => query({ namespaces });

const lastParts = (batches: readonly ListBatch[]) =>
  last(batches.flatMap(({ parts }) => (parts ? [parts] : [])));

test("a person of one namespace has its rows and the others refused, each part on its own", async () => {
  const batches = await settled(
    await open("rbacNamespaces", namespaced(["payments", "default", "auth"])),
  );
  const forbidden = { state: "forbidden", verb: "watch", resource: "pods" };
  const latest = last(batches);
  expect(latest?.status).toEqual({ state: "ready" });
  expect(lastParts(batches)).toEqual({
    count: 3,
    omitted: 0,
    unready: [
      {
        part: { kind: "namespace", name: "auth" },
        state: forbidden,
        shown: false,
      },
      {
        part: { kind: "namespace", name: "payments" },
        state: forbidden,
        shown: false,
      },
    ],
  });
  expect(latest?.total).toBeGreaterThan(0);
  const ids = batches.flatMap(({ window }) => window?.ids ?? []);
  expect(ids.length).toBeGreaterThan(0);
  expect(ids.every((id) => id.includes("/default/"))).toBe(true);

  const first = batches[0];
  expect(first?.status).toEqual({ state: "connecting" });
  expect(first?.total).toBe(0);
  expect(first?.parts?.unready).toHaveLength(3);
  expect(batches.map(({ status }) => status.state)).not.toContain("forbidden");
});

test("All namespaces of a person who may list namespaces says connecting with no part first, as the core does while it resolves, then has the rows of the one they read and counts the others left out, and the next list of the resource has its parts at once", async () => {
  const sub = await open("rbacNamespaces", namespaced([]));
  const first = await settled(sub);
  expect(first[0]).toMatchObject({
    status: { state: "connecting" },
    total: 0,
    columns: [],
    parts: { count: 1, unready: [], omitted: 0 },
  });
  expect(first[0]?.window?.ids ?? []).toEqual([]);
  expect(first[1]?.parts).toMatchObject({ count: 1, omitted: 11 });
  const latest = last(first);
  expect(latest?.status).toEqual({ state: "ready" });
  expect(lastParts(first)).toEqual({ count: 1, omitted: 11, unready: [] });
  expect(latest?.total).toBeGreaterThan(0);
  const ids = first.flatMap(({ window }) => window?.ids ?? []);
  expect(ids.length).toBeGreaterThan(0);
  expect(ids.every((id) => id.includes("/default/"))).toBe(true);
  expect(
    first
      .find((batch) => batch.columns?.length)
      ?.columns?.map((column) => column.name),
  ).toContain("Namespace");

  const again = await settled(
    await open("rbacNamespaces", namespaced([]), sub.backend),
  );
  expect(again[0]?.parts).toMatchObject({ count: 1, omitted: 11 });

  const names = sub.backend.invoke("namespaces_list", "prod-eu");
  await vi.advanceTimersByTimeAsync(50);
  expect(await names).toContain("default");
});

test("a typed selection of a person who may not list namespaces reads the namespaces they are bound in", async () => {
  const bound = await settled(
    await open("rbacTypedNamespaces", namespaced(["payments", "default"])),
  );
  expect(last(bound)?.status).toEqual({ state: "ready" });
  expect(lastParts(bound)).toEqual({ count: 2, omitted: 0, unready: [] });
  const ids = bound.flatMap(({ window }) => window?.ids ?? []);
  expect(ids.some((id) => id.includes("/payments/"))).toBe(true);
  expect(ids.some((id) => id.includes("/default/"))).toBe(true);
});

test("with more than three namespaces the last two wait for a stream, the first of them with the rows it listed", async () => {
  const names = ["auth", "default", "ledger", "payments", "search"];
  const batches = await settled(
    await open("partsQueued", namespaced([...names].reverse())),
  );
  const latest = last(batches);
  expect(latest?.status).toEqual({ state: "stale" });
  expect(lastParts(batches)).toEqual({
    count: 5,
    omitted: 0,
    unready: [
      {
        part: { kind: "namespace", name: "payments" },
        state: { state: "queued" },
        shown: true,
      },
      {
        part: { kind: "namespace", name: "search" },
        state: { state: "queued" },
        shown: false,
      },
    ],
  });
  const ids = batches.flatMap(({ window }) => window?.ids ?? []);
  const shownIn = (name: string) => ids.some((id) => id.includes(`/${name}/`));
  expect(names.map(shownIn)).toEqual([true, true, true, true, false]);

  const few = await settled(
    await open("partsQueued", namespaced(names.slice(0, 3))),
  );
  expect(last(few)?.status).toEqual({ state: "ready" });
  expect(lastParts(few)?.unready).toEqual([]);
});

test("a person with no cluster-wide list has none, whatever waits for a stream", async () => {
  const batches = await settled(await open("partsQueued", query()));
  expect(last(batches)?.status).toMatchObject({
    state: "forbidden",
    verb: "watch",
  });
  expect(last(batches)?.total).toBe(0);
});

test("a list says its parts in its first batch and again only when one changed", async () => {
  const batches = await settled(
    await open(
      "partsQueued",
      namespaced(["auth", "default", "ledger", "payments", "search"]),
    ),
  );
  expect(batches[0]?.parts).toMatchObject({ count: 5 });
  let known: string | undefined;
  for (const { parts } of batches) {
    if (parts) expect(JSON.stringify(parts)).not.toBe(known);
    known = parts ? JSON.stringify(parts) : known;
  }
  expect(batches.some(({ parts }) => parts === undefined)).toBe(true);
});

test("nodes, deployments and events come behind the same query view as pods", async () => {
  const deployments = await open(
    "ready",
    query({
      gvr: { group: "apps", version: "v1", resource: "deployments" },
      countBy: "Ready",
    }),
  );
  expect(deployments.batches[0]?.columns?.map((column) => column.name)).toEqual(
    [
      "Name",
      "Namespace",
      "Ready",
      "Up-to-date",
      "Available",
      "Age",
      "Containers",
      "Images",
      "Selector",
    ],
  );
  expect(
    deployments.batches[0]?.counts?.reduce(
      (sum, value) => sum + value.count,
      0,
    ),
  ).toBe(deployments.batches[0]?.total);
  const warnings = await open(
    "ready",
    query({
      gvr: { group: "", version: "v1", resource: "events" },
      countBy: "Type",
    }),
  );
  expect(
    warnings.batches[0]?.counts?.find((value) => value.value === "Warning")
      ?.count,
  ).toBeGreaterThan(0);
  const refused = createMockBackend("ready")
    .subscribe(
      "list_subscribe",
      query({ gvr: { group: "", version: "v1", resource: "secrets" } }),
      () => undefined,
    )
    .catch((error: unknown) => error);
  await vi.advanceTimersByTimeAsync(0);
  expect(await refused).toMatchObject({ code: "apply.kind-not-served" });
});

test("text matches the columns of priority 0 and those the query's choices show", async () => {
  const total = async (text: string, columns: Record<string, boolean> | null) =>
    (await open("ready", query({ text, columns }))).batches[0]?.total;
  expect(await total("<none>", null)).toBe(0);
  expect(await total("10.244.", null)).toBe(0);
  const scheduled = new Cluster("prod-eu", 5000, Date.now()).pods.filter(
    (pod) => pod.status !== "Pending",
  ).length;
  expect(await total("10.244.", { IP: true })).toBe(scheduled);
  expect(await total("kube-system", null)).toBeGreaterThan(0);
  expect(await total("kube-system", { Namespace: false })).toBe(0);
});

test("a choice for a column the list lacks does nothing", async () => {
  const one = await open(
    "ready",
    query({
      namespaces: ["payments"],
      text: "payments",
      columns: { Namespace: true, IP: true },
    }),
  );
  expect(one.batches[0]?.total).toBeGreaterThan(0);
});

test("a sort or countBy column the list lacks does nothing", async () => {
  const plain = await open("ready");
  const odd = await open(
    "ready",
    query({ sort: { column: "Bogus", descending: true }, countBy: "Bogus" }),
  );
  for (const sub of [plain, odd]) {
    await sub.ack();
    await sub.window(0, 10);
    await vi.advanceTimersByTimeAsync(10);
  }
  const ids = last(plain.batches)?.window?.ids;
  expect(ids).toHaveLength(10);
  expect(last(odd.batches)?.window?.ids).toEqual(ids);
  expect(odd.batches[0]?.counts).toEqual([]);
});

test("label selectors match the pods' labels, and one that does not parse is refused", async () => {
  const labelled = await open("ready", query({ labelSelector: "!app" }));
  expect(labelled.batches[0]?.total).toBe(5000);
  const none = await open("ready", query({ labelSelector: "app=api" }));
  expect(none.batches[0]?.total).toBe(0);
  const backend = createMockBackend();
  const pending = backend.subscribe(
    "list_subscribe",
    query({ labelSelector: "app in api" }),
    () => undefined,
  );
  const rejected = expect(pending).rejects.toMatchObject({
    kind: "invalidInput",
  });
  await vi.advanceTimersByTimeAsync(0);
  await rejected;
});

test("a field selector keeps the pods of one node, and one on a field pods lack fails the list as the server does", async () => {
  const pods = new Cluster("prod-eu", 5000, Date.now()).pods;
  const node = pods[0]?.node ?? "";
  const on = await open(
    "ready",
    query({ fieldSelector: `spec.nodeName=${node},` }),
  );
  expect(on.batches[0]?.total).toBe(
    pods.filter((pod) => pod.node === node && pod.status !== "Pending").length,
  );
  const off = await open(
    "ready",
    query({
      fieldSelector: `spec.nodeName!=${node},spec.restartPolicy=Always`,
    }),
  );
  expect(off.batches[0]?.total).toBe(
    pods.filter((pod) => pod.node !== node || pod.status === "Pending").length,
  );
  const wrong = await open(
    "ready",
    query({ fieldSelector: "spec.containers=api" }),
  );
  expect(wrong.batches[0]?.status).toEqual({
    state: "error",
    error: {
      code: "server.invalid",
      kind: "invalidInput",
      message: "field label not supported: spec.containers",
      server: { reason: "BadRequest", causes: [] },
    },
  });
  expect(wrong.batches[0]?.total).toBe(0);
});

test("a field selector takes old names and fields the server matches as empty, and refuses what does not parse", async () => {
  const pods = new Cluster("prod-eu", 5000, Date.now()).pods;
  const node = pods[0]?.node ?? "";
  const old = await open(
    "ready",
    query({ fieldSelector: `spec.host=${node}` }),
  );
  expect(old.batches[0]?.total).toBe(
    pods.filter((pod) => pod.node === node && pod.status !== "Pending").length,
  );
  const empty = await open("ready", query({ fieldSelector: "status.podIPs=" }));
  expect(empty.batches[0]?.total).toBe(5000);
  const completed = pods.find((pod) => pod.status === "Completed");
  const running = await open(
    "ready",
    query({
      fieldSelector: `status.phase=Running,metadata.name=${completed?.name ?? ""}`,
    }),
  );
  expect(running.batches[0]?.total).toBe(1);
  const broken = await open(
    "ready",
    query({ fieldSelector: "spec.foo=1,spec.nodeName" }),
  );
  expect(broken.batches[0]?.status).toMatchObject({
    state: "error",
    error: {
      kind: "invalidInput",
      message:
        "invalid selector: 'spec.foo=1,spec.nodeName'; can't understand 'spec.nodeName'",
    },
  });
  const unsorted = await open(
    "ready",
    query({ fieldSelector: "spec.foo=1,metadata.bar=2" }),
  );
  expect(unsorted.batches[0]?.status).toMatchObject({
    error: { message: "field label not supported: metadata.bar" },
  });
  const pending = pods.find((pod) => pod.status === "Pending");
  const unscheduled = await open(
    "ready",
    query({
      fieldSelector: `spec.nodeName=${pending?.node ?? ""},metadata.name=${pending?.name ?? ""}`,
    }),
  );
  expect(unscheduled.batches[0]?.total).toBe(0);
});

test("a pod that churn puts in a Deployment with a new hash joins its live list", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const pod = cluster.pods[0];
  if (!pod) throw new Error("a pod");
  const deployment = deploymentOf(pod);
  let owners: readonly string[] = [];
  new MockObject(
    {
      space: "prod-eu",
      gvr: { group: "apps", version: "v1", resource: "deployments" },
      namespaced: true,
      namespace: pod.namespace,
      name: deployment,
    },
    OVERVIEW,
    cluster,
    (batch) => {
      for (const section of batch.overview?.sections ?? [])
        for (const block of section.blocks)
          if (block.type === "list") owners = block.owners ?? [];
    },
  );
  vi.advanceTimersByTime(1);
  cluster.pods.push({
    ...pod,
    id: `${pod.id}-new`,
    name: `${deployment}-zzzzzzzz-new01`,
    generateName: `${deployment}-zzzzzzzz-`,
    templateHash: "zzzzzzzz",
  });
  const rows = KINDS["/v1/pods"]?.rows(cluster, false) ?? [];
  const listed = rows.filter(
    (row) => row.controller !== null && owners.includes(row.controller),
  );
  expect(listed.map((row) => row.id)).toContain(`${pod.id}-new`);
});

const OVERVIEW: ObjectParts = {
  overview: true,
  manifest: false,
  events: false,
  related: false,
  usage: false,
};

async function described(
  resource: string,
  group: string,
  namespace: string,
  name: string,
): Promise<ObjectBatch> {
  const backend = createMockBackend("ready");
  const batches: ObjectBatch[] = [];
  const pending = backend.subscribe(
    "object_open",
    {
      object: {
        space: "prod-eu",
        gvr: { group, version: "v1", resource },
        namespaced: true,
        namespace,
        name,
      },
      parts: OVERVIEW,
    },
    (batch) => batches.push(batch),
  );
  await vi.advanceTimersByTimeAsync(10);
  await pending;
  const first = batches[0];
  if (!first) throw new Error("no batch");
  return first;
}

test("a mock pod opens as the recorded pod in its state", async () => {
  const pods = new Cluster("prod-eu", 5000, Date.now()).pods;
  const crashing = pods.find((pod) => pod.status === "CrashLoopBackOff");
  const running = pods.find(
    (pod) => pod.status === "Running" && pod.ready === pod.containers,
  );
  if (!crashing || !running) throw new Error("prod-eu has both");
  const broken = await described("pods", "", crashing.namespace, crashing.name);
  expect(broken.overview?.sections[0]?.id).toBe("core.diagnostics");
  const healthy = await described("pods", "", running.namespace, running.name);
  expect(healthy.overview?.sections[0]?.id).toBe("core.containers");
  const completed = pods.find((pod) => pod.status === "Completed");
  if (!completed) throw new Error("prod-eu has a completed pod");
  const done = await described("pods", "", completed.namespace, completed.name);
  expect(done.overview?.sections[0]?.id).toBe("core.containers");
});

test("a mock pod's header says what its list row prints, whatever fixture stands for it", async () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const states = [
    "Running",
    "CrashLoopBackOff",
    "Pending",
    "ImagePullBackOff",
    "Completed",
  ];
  for (const status of states) {
    const pod = cluster.pods.find((candidate) => candidate.status === status);
    if (!pod) throw new Error(`prod-eu has a ${status} pod`);
    const header = (await described("pods", "", pod.namespace, pod.name))
      .overview?.header;
    const row = podCells(pod, false);
    const cell = (name: string) =>
      header?.printed.find((printed) => printed.column === name)?.value;
    expect(cell("Ready"), status).toBe(row[1]);
    expect(cell("Status"), status).toBe(row[2]);
    expect(cell("Restarts"), status).toBe(row[3]);
    expect(cell("Node"), status).toBe(
      status === "Pending" ? undefined : row[6],
    );
    expect(header?.node, status).toBe(status === "Pending" ? null : pod.node);
    expect(header?.owner?.name, status).toBe(deploymentOf(pod));
    expect(header?.vitals[0]?.value, status).toMatchObject({
      text: `${String(pod.ready)}/${String(pod.containers)}`,
    });
  }
});

test("a mock pod that has no finding says its own vitals in words, with its last restart as a time", async () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const pod = cluster.pods.find(
    (candidate) =>
      candidate.status === "Running" &&
      candidate.ready === candidate.containers &&
      candidate.lastRestart !== null,
  );
  const quiet = cluster.pods.find(
    (candidate) =>
      candidate.status === "Running" &&
      candidate.ready === candidate.containers &&
      candidate.lastRestart === null,
  );
  if (!pod || !quiet) throw new Error("prod-eu has both");
  const header = (await described("pods", "", pod.namespace, pod.name)).overview
    ?.header;
  const restarts = Number.parseInt(pod.restarts, 10);
  expect(header?.sentence).toEqual([
    {
      type: "text",
      text: `${String(pod.ready)}/${String(pod.containers)} ready · ${String(restarts)} restart${restarts === 1 ? "" : "s"}, last `,
    },
    { type: "ago", at: new Date(pod.lastRestart ?? 0).toISOString() },
  ]);
  expect(header?.vitals[1]).toMatchObject({
    label: "Restarts",
    value: { type: "text", text: String(restarts) },
    note: [{ type: "ago" }],
  });
  const calm = (await described("pods", "", quiet.namespace, quiet.name))
    .overview?.header;
  expect(calm?.sentence).toEqual([
    {
      type: "text",
      text: `${String(quiet.ready)}/${String(quiet.containers)} ready · no restarts`,
    },
  ]);
  const broken = cluster.pods.find((p) => p.status === "CrashLoopBackOff");
  if (!broken) throw new Error("prod-eu has a crashing pod");
  const crash = (await described("pods", "", broken.namespace, broken.name))
    .overview?.header;
  expect(crash?.sentence).toEqual([
    { type: "text", text: `Container ${containerOf(broken)} keeps crashing` },
  ]);
  expect(crash?.vitals[1]?.value).toMatchObject({
    type: "toned",
    tone: "warning",
  });
});

test("a mock Deployment lists the mock pods of its ReplicaSets", async () => {
  const pods = new Cluster("prod-eu", 5000, Date.now()).pods;
  const pod = pods[0];
  if (!pod) throw new Error("a pod");
  const name = pod.generateName.slice(0, -`${pod.templateHash}-`.length - 1);
  const batch = await described("deployments", "apps", pod.namespace, name);
  const list = batch.overview?.sections
    .flatMap((section) => section.blocks)
    .find((block) => block.type === "list");
  if (list?.type !== "list") throw new Error("a live list");
  expect(list.namespace).toBe(pod.namespace);
  const row = KINDS["apps/v1/deployments"]
    ?.rows(new Cluster("prod-eu", 5000, Date.now()), false)
    .find((candidate) => candidate.cells[0] === name);
  expect(
    batch.overview?.header.printed.map((cell) => cell.value),
    "the header prints what the list's row does",
  ).toEqual(
    [
      row?.cells[1],
      row?.cells[2],
      row?.cells[3],
      row?.cells[5],
      row?.cells[6],
      row?.cells[7],
    ].map(String),
  );
  const owned = await open(
    "ready",
    query({
      namespaces: [pod.namespace],
      owners: list.owners,
    }),
  );
  expect(owned.batches[0]?.total).toBe(
    pods.filter(
      (candidate) =>
        candidate.namespace === pod.namespace &&
        candidate.generateName === `${name}-${candidate.templateHash}-`,
    ).length,
  );
  expect(owned.batches[0]?.total).toBeGreaterThan(0);
});

test("a regex that does not parse is refused at subscribe", async () => {
  const backend = createMockBackend();
  const pending = backend.subscribe(
    "list_subscribe",
    query({ text: "/web-[/" }),
    () => undefined,
  );
  const rejected = expect(pending).rejects.toMatchObject({
    kind: "invalidInput",
  });
  await vi.advanceTimersByTimeAsync(0);
  await rejected;
});

async function call<T>(pending: Promise<T>): Promise<T> {
  await vi.advanceTimersByTimeAsync(0);
  return pending;
}

test("opening a context without a space creates its space once", async () => {
  const backend = createMockBackend();
  const before = await call(backend.invoke("spaces_list", null));
  const space = await call(backend.invoke("space_open", "kind-local"));
  expect(space).toEqual({
    id: "kind-local",
    name: "kind-local",
    contexts: ["kind-local"],
  });
  const again = await call(backend.invoke("space_open", "kind-local"));
  expect(again).toBe(space);
  const after = await call(backend.invoke("spaces_list", null));
  expect(after).toHaveLength(before.length + 1);
});

test("opening a context that has a space returns that space", async () => {
  const backend = createMockBackend();
  const space = await call(backend.invoke("space_open", "staging"));
  expect(space.id).toBe("staging");
});

test("opening an unknown context fails as unlisted", async () => {
  const backend = createMockBackend();
  const failed = backend
    .invoke("space_open", "nowhere")
    .catch((e: unknown) => e);
  await vi.advanceTimersByTimeAsync(0);
  expect(await failed).toMatchObject({ code: "context.not-listed" });
});

test("a schema comes recorded for a few kinds and is not found for the others", async () => {
  const backend = createMockBackend();
  const schemaOf = async (group: string, version: string, kind: string) =>
    JSON.parse(
      await call(
        backend.invoke("schema_get", {
          space: "prod-eu",
          group,
          version,
          kind,
        }),
      ),
    ) as {
      $schema: string;
      properties: { apiVersion: { enum: string[] }; kind: { enum: string[] } };
      definitions: Record<string, unknown>;
    };

  for (const [group, version, kind, apiVersion] of [
    ["apps", "v1", "Deployment", "apps/v1"],
    ["", "v1", "Pod", "v1"],
    ["", "v1", "ConfigMap", "v1"],
    ["kwok.x-k8s.io", "v1alpha1", "Stage", "kwok.x-k8s.io/v1alpha1"],
  ] as const) {
    const schema = await schemaOf(group, version, kind);
    expect(schema.$schema).toBe("http://json-schema.org/draft-07/schema#");
    expect(schema.properties.apiVersion.enum).toEqual([apiVersion]);
    expect(schema.properties.kind.enum).toEqual([kind]);
    expect(
      schema.definitions["io.k8s.apimachinery.pkg.apis.meta.v1.ObjectMeta"],
    ).toBeDefined();
  }

  for (const [request, code] of [
    [
      { space: "prod-eu", group: "apps", version: "v1", kind: "Nothing" },
      "openapi.no-kind",
    ],
    [
      { space: "nowhere", group: "apps", version: "v1", kind: "Deployment" },
      "space.not-found",
    ],
  ] as const) {
    const failed = backend
      .invoke("schema_get", request)
      .catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(0);
    expect(await failed).toMatchObject({ code });
  }
});

test("state loads what was stored, all of a set or none", async () => {
  const backend = createMockBackend();
  expect(await call(backend.invoke("state_load", null))).toEqual({
    app: {},
    spaces: {},
  });
  await call(
    backend.invoke("state_set", [
      { space: null, key: "history", value: "[]" },
      { space: "prod-eu", key: "namespaces", value: '["default"]' },
    ]),
  );
  const failed = backend
    .invoke("state_set", [
      { space: null, key: "kept", value: "1" },
      { space: "nowhere", key: "lost", value: "1" },
    ])
    .catch((e: unknown) => e);
  await vi.advanceTimersByTimeAsync(0);
  expect(await failed).toMatchObject({ code: "space.not-found" });
  expect(await call(backend.invoke("state_load", null))).toEqual({
    app: { history: "[]" },
    spaces: { "prod-eu": { namespaces: '["default"]' } },
  });
});

test("counts follow the rows once a live list syncs", async () => {
  const { batches, ack } = await open("live", query({ countBy: "Status" }));
  for (let i = 0; i < 40; i++) {
    await ack();
    await vi.advanceTimersByTimeAsync(50);
  }
  const counts = batches.flatMap((batch) =>
    batch.counts ? [batch.counts] : [],
  );
  const latest = counts[counts.length - 1] ?? [];
  expect(latest.reduce((sum, value) => sum + value.count, 0)).toBe(5000);
});

test("a change of counts alone sends a batch with the new counts", async () => {
  const { batches, ack } = await open("live", query({ countBy: "Status" }));
  for (let ms = 0; ms < 4000; ms += 50) {
    await ack();
    await vi.advanceTimersByTimeAsync(50);
  }
  const ready = batches.findIndex((batch) => batch.status.state === "ready");
  const after = batches.slice(ready + 1);
  expect(ready).toBeGreaterThan(0);
  expect(after.length).toBeGreaterThan(0);
  expect(after.every((batch) => batch.counts !== null)).toBe(true);
  after.forEach((batch, i) => {
    expect(batch.counts).not.toEqual(batches[ready + i]?.counts);
  });
});

test("no countBy, no counts", async () => {
  const { batches } = await open("ready");
  expect(batches.every((batch) => batch.counts === null)).toBe(true);
});

test("values keep their rows, and the counts stay those of every value", async () => {
  const all = await open("ready", query({ countBy: "Status" }));
  const picked = await open(
    "ready",
    query({
      countBy: "Status",
      values: { column: "Status", values: ["CrashLoopBackOff", "Error"] },
    }),
  );
  const counts = all.batches[0]?.counts ?? [];
  const count = (value: string) =>
    counts.find((counted) => counted.value === value)?.count ?? 0;
  expect(picked.batches[0]?.total).toBe(
    count("CrashLoopBackOff") + count("Error"),
  );
  expect(picked.batches[0]?.total).toBeGreaterThan(0);
  expect(picked.batches[0]?.counts).toEqual(counts);
});

test("values of a column the list lacks keep every row", async () => {
  const { batches } = await open(
    "ready",
    query({ values: { column: "Bogus", values: ["x"] } }),
  );
  expect(batches[0]?.total).toBe(5000);
});

test("a grouped list sends its groups, and its window skips the collapsed ones", async () => {
  const grouped = await open(
    "ready",
    query({ groupBy: { column: "Status", collapsed: [] } }),
  );
  const groups = grouped.batches[0]?.groups ?? [];
  expect(groups.map((group) => group.value)).toEqual(
    groups.map((group) => group.value).sort(natural),
  );
  expect(groups.reduce((sum, group) => sum + group.rows, 0)).toBe(5000);
  const running = groups.find((group) => group.value === "Running")?.rows;
  expect(running).toBeGreaterThan(0);

  const collapsed = await open(
    "ready",
    query({ groupBy: { column: "Status", collapsed: ["Running"] } }),
  );
  await collapsed.ack();
  await collapsed.window(0, 5000);
  await vi.advanceTimersByTimeAsync(10);
  const batch = last(collapsed.batches);
  expect(batch?.total).toBe(5000);
  expect(batch?.window?.ids).toHaveLength(5000 - (running ?? 0));
  expect(collapsed.batches[0]?.groups).toEqual(groups);
});

test("groups come once a list knows its columns, empty until it shows rows", async () => {
  for (const [scenario, groups] of [
    ["connecting", null],
    ["syncing", []],
  ] as const) {
    const sub = await open(
      scenario,
      query({ groupBy: { column: "Status", collapsed: [] } }),
    );
    expect(sub.batches[0]?.groups, scenario).toEqual(groups);
  }
  const odd = await open(
    "ready",
    query({ groupBy: { column: "Bogus", collapsed: [""] } }),
  );
  expect(odd.batches[0]?.groups).toBeNull();
  expect(odd.batches[0]?.total).toBe(5000);
});

test("a request for an idle plugin's credential starts its run, and only https and local http links open", async () => {
  vi.useRealTimers();
  const backend = createMockBackend("review");
  await backend.invoke("exec_trust", ["azure-prod-eu"]);
  const seen: string[] = [];
  const first = await backend.subscribe(
    "context_auth_watch",
    "prod-eu",
    (auth) => {
      if (auth.state === "plugin") seen.push(auth.status.state);
    },
  );
  expect(first).toMatchObject({ state: "plugin", status: { state: "idle" } });
  await expect(backend.invoke("cluster_version", "prod-eu")).rejects.toThrow(
    "gave no credential yet",
  );
  expect(seen).toContain("running");
  await expect(
    backend.invoke("url_open", "http://localhost:1@example.com/"),
  ).rejects.toThrow("only https links");
});

test("a second context_auth_watch replaces the first, as Rust keeps one follower of a webview", async () => {
  const backend = createMockBackend();
  const first: ContextAuth[] = [];
  const second: ContextAuth[] = [];
  const watch = async (context: string, into: ContextAuth[]) => {
    const pending = backend.subscribe("context_auth_watch", context, (auth) =>
      into.push(auth),
    );
    await vi.advanceTimersByTimeAsync(0);
    await pending;
  };
  await watch("prod-eu", first);
  await watch("staging", second);
  for (const context of ["prod-eu", "staging"]) {
    const signed = backend.invoke("context_sign_in", context);
    await vi.advanceTimersByTimeAsync(10_000);
    await signed;
  }
  expect(first).toEqual([]);
  expect(second.map((auth) => auth.state)).toContain("plugin");
  expect(second.length).toBeGreaterThan(0);
});

test("the webview's errors reach the console, which stands for the diagnostics log", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const backend = createMockBackend();
  const logged = backend.invoke("diagnostics_log", {
    level: "warn",
    message: "a part crashed",
    stack: null,
    source: "react-caught",
  });
  await vi.advanceTimersByTimeAsync(50);
  await logged;
  expect(warn).toHaveBeenCalledWith("[react-caught] a part crashed", "");
  warn.mockRestore();
});

test("the report is the one Rust renders from a recorded log, and opening and saving it are logged", async () => {
  const info = vi.spyOn(console, "info").mockImplementation(() => undefined);
  const backend = createMockBackend();
  const settled = async <T>(answer: Promise<T>): Promise<T> => {
    await vi.advanceTimersByTimeAsync(50);
    return answer;
  };

  const report = await settled(backend.invoke("report_problem", null));
  expect(report.facts.map((fact) => fact.id)).toEqual([
    "twigo",
    "system",
    "engine",
    "kubernetes",
    "lastPanic",
  ]);
  expect(report.log).toContain("context=<context-1>");
  expect(report.log).not.toContain("prod-eu");
  expect(report.hidden.names).toBeGreaterThan(0);

  const request = { facts: ["twigo" as const] };
  expect(
    await settled(backend.invoke("report_open_issue", request)),
  ).toBeNull();
  expect(info).toHaveBeenCalledWith("[report_open_issue]", request);

  const saved = await settled(backend.invoke("report_save", { text: "a" }));
  expect(saved).toMatch(/twigo-report-\d{4}-\d{2}-\d{2}\.txt$/);
  expect(info).toHaveBeenCalledWith("[report_save]", { text: "a" });
  info.mockRestore();
});

test("a request runs a failed unattended plugin again, as Rust holds only a sign-in's failure", async () => {
  vi.useRealTimers();
  const backend = createMockBackend("pluginFailed");
  const seen: string[] = [];
  await backend.subscribe("context_auth_watch", "prod-eu", (auth) => {
    if (auth.state === "plugin") seen.push(auth.status.state);
  });
  await expect(backend.invoke("cluster_version", "prod-eu")).rejects.toThrow(
    "gave no credential yet",
  );
  expect(seen).toEqual(["running"]);
  await vi.waitFor(() => {
    expect(seen).toEqual(["running", "running", "failed"]);
  });
});

function sectionOf(batch: ObjectBatch, id: string) {
  const found = batch.overview?.sections.find((section) => section.id === id);
  if (!found) throw new Error(`no ${id}`);
  return found;
}

function lastOf<T>(items: readonly T[]): T | undefined {
  return items[items.length - 1];
}

function near(moment: string | null | undefined, expected: number): boolean {
  return Math.abs(Date.parse(moment ?? "") - expected) < 100;
}

function said(spans: readonly { type: string; text?: string }[]): string {
  return spans.map((span) => span.text ?? "<ago>").join("");
}

test("a mock pod's Containers summary counts the cards it lists", async () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const crashing = cluster.pods.filter(
    (pod) => pod.status === "CrashLoopBackOff" && pod.containers >= 2,
  );
  const pods = [
    ...crashing.slice(0, 6),
    ...cluster.pods
      .filter((pod) => pod.status === "Running" && pod.containers >= 2)
      .slice(0, 6),
  ];
  expect(pods.length).toBeGreaterThan(4);
  for (const pod of pods) {
    const batch = await described("pods", "", pod.namespace, pod.name);
    const containers = sectionOf(batch, "core.containers");
    const cards = containers.blocks.flatMap((block) =>
      block.type === "containers" ? block.containers : [],
    );
    const failing = cards.filter(
      (card) => card.state?.tone === "danger",
    ).length;
    const unready = cards.filter(
      ({ state }) => state?.tone === "warning" && state.running && !state.ready,
    ).length;
    const running = cards.filter((card) => card.state?.running).length;
    expect(said(containers.summary), pod.name).toBe(
      failing === 0 && unready === 0 && running > 0
        ? `${String(running)} running`
        : `${String(cards.length)}${failing > 0 ? ` · ${String(failing)} failing` : ""}${unready > 0 ? ` · ${String(unready)} not ready` : ""}`,
    );
  }
  const healthy = pods.find(
    (pod) => pod.status === "Running" && pod.ready === pod.containers,
  );
  if (!healthy) throw new Error("prod-eu has a healthy pod of two containers");
  const quiet = await described("pods", "", healthy.namespace, healthy.name);
  expect(said(sectionOf(quiet, "core.containers").summary)).toBe(
    `${String(healthy.containers)} running`,
  );
  const two = crashing.find((pod) => pod.containers === 2);
  if (!two)
    throw new Error("prod-eu has a crash-looping pod of two containers");
  const batch = await described("pods", "", two.namespace, two.name);
  expect(said(sectionOf(batch, "core.containers").summary)).toBe(
    finishedInit(two) ? "3 · 1 failing" : "2 · 1 failing",
  );
});

test("a mock pod that completed says when, and every pod's page dates itself as its row does", async () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const done = cluster.pods.find((pod) => pod.status === "Completed");
  if (!done) throw new Error("prod-eu has a completed pod");
  const batch = await described("pods", "", done.namespace, done.name);
  const sentence = batch.overview?.header.sentence ?? [];
  expect(sentence[0]).toEqual({ type: "text", text: "Finished " });
  expect(sentence[1]?.type).toBe("ago");
  expect(sentence).toHaveLength(2);
  for (const pod of [done, cluster.pods[0]]) {
    if (!pod) throw new Error("a pod");
    const page = await described("pods", "", pod.namespace, pod.name);
    const at = page.overview?.header.created;
    expect(near(at, pod.created)).toBe(true);
    const metadata = sectionOf(page, "core.metadata");
    const field = metadata.blocks
      .flatMap((block) => (block.type === "fields" ? block.fields : []))
      .find((candidate) => candidate.label === "Created");
    expect(field?.value).toEqual({ type: "time", at });
  }
});

function opened(
  cluster: Cluster,
  group: string,
  resource: string,
  namespace: string,
  name: string,
): Overview {
  const batches: ObjectBatch[] = [];
  new MockObject(
    {
      space: "prod-eu",
      gvr: { group, version: "v1", resource },
      namespaced: namespace !== "",
      namespace: namespace === "" ? null : namespace,
      name,
    },
    OVERVIEW,
    cluster,
    (batch) => batches.push(batch),
  );
  vi.advanceTimersByTime(1);
  const overview = batches[0]?.overview;
  if (!overview) throw new Error(`no ${name}`);
  return overview;
}

function section(overview: Overview, id: string): Section {
  const found = overview.sections.find((candidate) => candidate.id === id);
  if (!found) throw new Error(`no ${id}`);
  return found;
}

function fieldsOf(overview: Overview, id: string): Field[] {
  return section(overview, id).blocks.flatMap((block) =>
    block.type === "fields" ? block.fields : [],
  );
}

test("a mock Deployment's page says its own counts, ReplicaSets and image, and one below what its strategy keeps carries the Available finding", () => {
  const small = new Cluster("qa", POD_COUNT.qa ?? 0, Date.now());
  const large = new Cluster("prod-eu", POD_COUNT["prod-eu"] ?? 0, Date.now());
  const keeps = (replicas: number) => replicas - Math.floor(replicas / 4);
  const short = deployments(small).find(
    ({ ready, replicas }) => ready < keeps(replicas),
  );
  const slack = deployments(large).find(
    ({ ready, replicas }) => ready < replicas && ready >= keeps(replicas),
  );
  const whole = deployments(large).find(
    ({ replicas, ready }) => replicas > 0 && ready === replicas,
  );
  if (!short || !slack || !whole) throw new Error("the mock has all three");
  const clusterOf = (deployment: typeof short) =>
    deployment === short ? small : large;
  for (const deployment of [short, slack, whole]) {
    const cluster = clusterOf(deployment);
    const { namespace, name, replicas, ready, templateHash, image } =
      deployment;
    const page = opened(cluster, "apps", "deployments", namespace, name);
    const { header } = page;
    const counts = `${String(ready)}/${String(replicas)}`;
    expect(header.vitals[0]?.value).toMatchObject({ text: counts });
    const transitions = new Map(
      conditionsOf(page).map(({ type, lastTransition }) => [
        type,
        lastTransition,
      ]),
    );
    const made = new Date(deployment.created).toISOString();
    expect(transitions.get("Progressing"), name).toBe(made);
    if (deployment === short) {
      expect(transitions.get("Available"), name).not.toBe(made);
    } else {
      expect(transitions.get("Available"), name).toBe(made);
    }
    expect(near(header.created, deployment.created)).toBe(true);
    expect(
      header.printed.find(({ column }) => column === "Images")?.value,
    ).toBe(image);
    const rollout = section(page, "core.rollout");
    expect(rollout.tone, name).toBeNull();
    const rows = fieldsOf(page, "core.rollout");
    expect(rows.find(({ label }) => label === "Replicas")?.value).toEqual({
      type: "text",
      text: `${String(replicas)} desired | ${String(replicas)} updated | ${String(replicas)} total | ${String(ready)} available | ${String(replicas - ready)} unavailable`,
    });
    const set = `${name}-${templateHash}`;
    expect(rows.find(({ label }) => label === "New ReplicaSet")?.value).toEqual(
      {
        type: "link",
        target: {
          group: "apps",
          version: "v1",
          kind: "ReplicaSet",
          namespace,
          name: set,
        },
        text: `${set} (${String(replicas)}/${String(replicas)} replicas created)`,
      },
    );
    const [history, previous] = rollout.blocks.flatMap((block) =>
      block.type === "table" ? block.rows : [],
    );
    expect(history?.[1]).toMatchObject({ type: "link", target: { name: set } });
    expect(history?.[2]).toEqual({ type: "code", text: image });
    expect(history?.[3]).toEqual({ type: "text", text: counts });
    const [card] = section(page, "core.template").blocks.flatMap((block) =>
      block.type === "containers" ? block.containers : [],
    );
    expect([card?.name, card?.image]).toEqual([deployment.container, image]);
    expect(said(section(page, "core.template").summary)).toBe(
      image.split("/").pop(),
    );
    const progressing = section(page, "core.conditions").blocks.flatMap(
      (block) => (block.type === "conditions" ? block.conditions : []),
    );
    expect(
      progressing.find(({ type }) => type === "Progressing")?.message,
    ).toBe(`ReplicaSet "${set}" has successfully progressed.`);
    const update = fieldsOf(page, "core.strategy").find(
      ({ label }) => label === "Strategy",
    )?.value;
    expect(update?.type === "text" ? update.text : null).toContain(
      "25% max unavailable",
    );
    expect(said(section(page, "core.strategy").summary)).toBe(
      `RollingUpdate · ${String(replicas)} replica${replicas === 1 ? "" : "s"}`,
    );
    const age = lastOf(rollout.summary);
    expect(said(rollout.summary)).toContain("revision");
    expect(
      age?.type === "ago" && near(age.at, deployment.firstPod),
      "the revision's age is its first pod's, as its sentence says",
    ).toBe(true);
    expect(
      deployment.created,
      "a Deployment is older than its pods",
    ).toBeLessThan(deployment.firstPod);
    expect(
      history?.[4]?.type === "time" && near(history[4].at, deployment.firstPod),
      "its ReplicaSet began with its first pod",
    ).toBe(true);
    expect(
      previous?.[4]?.type === "time" &&
        near(previous[4].at, deployment.created),
      "the old ReplicaSet began with the Deployment",
    ).toBe(true);
    if (ready === replicas) expect(lastOf(header.sentence)).toEqual(age);
  }

  const title = "Fewer pods are available than it needs";
  const shortPage = opened(
    small,
    "apps",
    "deployments",
    short.namespace,
    short.name,
  );
  expect(shortPage.sections[0]?.id).toBe("core.diagnostics");
  expect(shortPage.header.sentence).toEqual([{ type: "text", text: title }]);
  const pods = section(shortPage, "core.pods");
  expect([said(pods.summary), pods.tone]).toEqual([title, "warning"]);
  const conditions = section(shortPage, "core.conditions");
  const [list] = conditions.blocks;
  if (list?.type !== "conditions") throw new Error("conditions");
  expect(
    list.conditions.map(({ type, status, explained }) => [
      type,
      status,
      explained,
    ]),
  ).toEqual([
    ["Available", "False", true],
    ["Progressing", "True", false],
  ]);
  expect([conditions.tone, conditions.fold, said(conditions.summary)]).toEqual([
    "warning",
    "folded",
    "1 of 2 ok",
  ]);
  const [diagnostics] = shortPage.sections[0]?.blocks ?? [];
  const since =
    diagnostics?.type === "diagnostics"
      ? diagnostics.findings[0]?.detail.find((span) => span.type === "ago")
      : undefined;
  const transition = list.conditions.find(
    ({ type }) => type === "Available",
  )?.lastTransition;
  expect(since?.type === "ago" && since.at).toBe(transition);

  const slackPage = opened(
    large,
    "apps",
    "deployments",
    slack.namespace,
    slack.name,
  );
  expect(slackPage.sections[0]?.id).toBe("core.rollout");
  const unready = section(slackPage, "core.pods");
  expect([said(unready.summary), unready.tone]).toEqual([
    `${String(slack.ready)}/${String(slack.replicas)} ready`,
    null,
  ]);
  expect(section(slackPage, "core.conditions").tone).toBeNull();

  const wholePage = opened(
    large,
    "apps",
    "deployments",
    whole.namespace,
    whole.name,
  );
  expect(wholePage.sections[0]?.id).toBe("core.rollout");
  expect(said(section(wholePage, "core.pods").summary)).toBe(
    `${String(whole.ready)}/${String(whole.replicas)} ready`,
  );
  expect(said(section(wholePage, "core.conditions").summary)).toBe("2 of 2 ok");
});

test("a mock Deployment carries the Available finding exactly where its pods fall below what its strategy keeps", () => {
  const cluster = new Cluster("kind-local", POD_COUNT["kind-local"] ?? 0, 0);
  let found = 0;
  for (const { namespace, name, ready, replicas } of deployments(cluster)) {
    const page = opened(cluster, "apps", "deployments", namespace, name);
    const finding = page.sections[0]?.id === "core.diagnostics";
    found += finding ? 1 : 0;
    expect(finding, `${name}: ${String(ready)} of ${String(replicas)}`).toBe(
      ready < replicas - Math.floor(replicas / 4),
    );
  }
  expect(found).toBeGreaterThan(0);
});

test("a mock pod's Placement says its own node and addresses, as its header and its row do", () => {
  const cluster = new Cluster("qa", POD_COUNT.qa ?? 0, Date.now());
  const states = [
    "Running",
    "CrashLoopBackOff",
    "Completed",
    "ContainerCreating",
  ];
  for (const status of states) {
    const pod = cluster.pods.find((candidate) => candidate.status === status);
    if (!pod) throw new Error(`qa has a ${status} pod`);
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const host = cluster.nodes.find(({ name }) => name === pod.node);
    expect(page.header.node, pod.name).toBe(pod.node);
    const rows = fieldsOf(page, "core.placement");
    const value = (label: string) => rows.find((row) => row.label === label);
    expect(value("Node")?.value).toMatchObject({
      type: "link",
      target: { kind: "Node", name: pod.node },
      text: pod.node,
    });
    expect(value("Pod IP")?.value).toEqual({ type: "code", text: pod.ip });
    expect(value("Host IP")?.value).toEqual({ type: "code", text: host?.ip });
    expect(said(section(page, "core.placement").summary)).toBe(
      `${pod.node} · ${pod.ip}`,
    );
    const cells = Object.fromEntries(
      page.header.printed.map(({ column, value: cell }) => [column, cell]),
    );
    expect([cells.Node, cells.IP]).toEqual([pod.node, pod.ip]);
    expect(JSON.stringify(page)).not.toContain("control-plane");
  }

  const orphan = cluster.pods.find((pod) => pod.status === "Running");
  if (!orphan) throw new Error("qa has a running pod");
  cluster.deleteNode(orphan.node);
  const page = opened(cluster, "", "pods", orphan.namespace, orphan.name);
  expect(
    fieldsOf(page, "core.placement").map(({ label }) => label),
    "its node is gone, so its address is unknown",
  ).not.toContain("Host IP");
});

test("a completed mock pod shows its containers terminated and its readiness as a state", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const pods = cluster.pods
    .filter((pod) => pod.status === "Completed")
    .slice(0, 6);
  expect(pods.length).toBeGreaterThan(2);
  for (const pod of pods) {
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const containers = section(page, "core.containers");
    const cards = containers.blocks.flatMap((block) =>
      block.type === "containers" ? block.containers : [],
    );
    expect(cards.length).toBeGreaterThanOrEqual(pod.containers);
    for (const [index, card] of cards.entries()) {
      expect(card.state, card.name).toEqual({
        text: "Terminated · Completed",
        tone: "neutral",
        ready: false,
        running: false,
        restarts: index === 0 ? Number.parseInt(pod.restarts, 10) : 0,
      });
      expect(card.fields.map(({ label }) => label)).toEqual(
        index === 0 && pod.lastRestart !== null && restartCount(pod) > 0
          ? ["Exited", "Last exit"]
          : ["Exited"],
      );
      expect(exitOf(card.fields, "Exited")).toEqual({
        how: "code 0 · ",
        at: new Date(finishedAt(pod)).toISOString(),
      });
    }
    expect([containers.tone, said(containers.summary)]).toEqual([
      null,
      String(cards.length),
    ]);
    const conditions = section(page, "core.conditions");
    const [list] = conditions.blocks;
    if (list?.type !== "conditions") throw new Error("conditions");
    expect(
      list.conditions.map(({ type, status, tone, reason, explained }) => [
        type,
        status,
        tone,
        reason,
        explained,
      ]),
    ).toEqual([
      ["PodReadyToStartContainers", "False", "neutral", "PodCompleted", false],
      ["Initialized", "True", "neutral", "PodCompleted", false],
      ["Ready", "False", "neutral", "PodCompleted", false],
      ["ContainersReady", "False", "neutral", "PodCompleted", false],
      ["PodScheduled", "True", "success", null, false],
    ]);
    expect([
      conditions.tone,
      conditions.fold,
      said(conditions.summary),
    ]).toEqual([null, "folded", "1 of 1 ok"]);
    const stamped = new Map(
      list.conditions.map(({ type, lastTransition }) => [type, lastTransition]),
    );
    const finished = new Date(finishedAt(pod)).toISOString();
    expect([
      stamped.get("Initialized"),
      ...["PodReadyToStartContainers", "Ready", "ContainersReady"].map((type) =>
        stamped.get(type),
      ),
    ]).toEqual([
      new Date(pod.created + 2000).toISOString(),
      finished,
      finished,
      finished,
    ]);
    expect(page.header.vitals[0]?.value).toMatchObject({
      type: "text",
      text: `0/${String(pod.containers)}`,
    });
  }
});

test("a mock pod's Restarts are toned only for a container that crashes or failed", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const restarted = (status: string) => {
    const pod = cluster.pods.find(
      (candidate) =>
        candidate.status === status && candidate.restarts.startsWith("1 "),
    );
    if (!pod) throw new Error(`prod-eu has a ${status} pod that restarted`);
    return pod;
  };
  const crashing = cluster.pods.find(
    (pod) => pod.status === "CrashLoopBackOff",
  );
  const running = restarted("Running");
  if (!crashing) throw new Error("prod-eu has a crash loop");
  running.ready = 0;
  for (const [pod, tone] of [
    [crashing, "toned"],
    [running, "text"],
  ] as const) {
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const restarts = page.header.vitals.find(
      ({ label }) => label === "Restarts",
    );
    expect(restarts?.value.type, pod.status).toBe(tone);
  }
});

test("a mock Job and CronJob say when they were made and what their rows print", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const cells = (kind: string, id: string) =>
    KINDS[kind]?.rows(cluster, false).find((row) => row.id === id)?.cells ?? [];
  const printedAs = (page: Overview) =>
    new Map(page.header.printed.map(({ column, value }) => [column, value]));
  const createdIn = (page: Overview) =>
    fieldsOf(page, "core.metadata").find(({ label }) => label === "Created")
      ?.value;

  for (const job of cluster.jobs.slice(0, 3)) {
    const page = opened(cluster, "batch", "jobs", job.namespace, job.name);
    const row = cells("batch/v1/jobs", job.id);
    const shown = printedAs(page);
    expect([
      shown.get("Status"),
      shown.get("Completions"),
      shown.get("Duration"),
    ]).toEqual([row[1], row[2], row[3] === "" ? undefined : row[3]]);
    expect(near(page.header.created, job.created)).toBe(true);
    expect(createdIn(page)).toEqual({ type: "time", at: page.header.created });
  }
  for (const cronJob of cluster.cronJobs.slice(0, 3)) {
    const page = opened(
      cluster,
      "batch",
      "cronjobs",
      cronJob.namespace,
      cronJob.name,
    );
    const row = cells("batch/v1/cronjobs", cronJob.id);
    const shown = printedAs(page);
    expect([
      shown.get("Schedule"),
      shown.get("Suspend"),
      shown.get("Active"),
      shown.get("Last Schedule"),
    ]).toEqual([row[1], row[3], String(row[4]), row[5]]);
    expect(near(page.header.created, cronJob.created)).toBe(true);
    expect(createdIn(page)).toEqual({ type: "time", at: page.header.created });
  }
});

function cardsOf(page: Overview) {
  return section(page, "core.containers").blocks.flatMap((block) =>
    block.type === "containers" ? block.containers : [],
  );
}

function conditionsOf(page: Overview) {
  return section(page, "core.conditions").blocks.flatMap((block) =>
    block.type === "conditions" ? block.conditions : [],
  );
}

function eventsOf(page: Overview) {
  return section(page, "core.events").blocks.flatMap((block) =>
    block.type === "events" ? block.events : [],
  );
}

function findingsOf(page: Overview) {
  return page.sections
    .filter(({ id }) => id === "core.diagnostics")
    .flatMap(({ blocks }) => blocks)
    .flatMap((block) => (block.type === "diagnostics" ? block.findings : []));
}

function timeOf(fields: readonly Field[], label: string): string | undefined {
  const value = fields.find((field) => field.label === label)?.value;
  return value?.type === "time" ? value.at : undefined;
}

function exitOf(
  fields: readonly Field[],
  label = "Last exit",
): { how: string; at: string } | undefined {
  const value = fields.find((field) => field.label === label)?.value;
  if (value?.type !== "spans") return undefined;
  const [how, when] = value.spans;
  return how?.type === "text" && when?.type === "ago"
    ? { how: how.text, at: when.at }
    : undefined;
}

test("a mock pod's first container, image and events are its Deployment's and its own", () => {
  const cluster = new Cluster("qa", POD_COUNT.qa ?? 0, Date.now());
  for (const status of [
    "Running",
    "CrashLoopBackOff",
    "ImagePullBackOff",
    "ContainerCreating",
  ]) {
    const pod = cluster.pods.find(
      (candidate) =>
        candidate.status === status &&
        (status !== "Running" || candidate.containers >= 2),
    );
    if (!pod) throw new Error(`qa has a ${status} pod`);
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const [card, second] = cardsOf(page).filter(({ role }) => role !== "init");
    const container = containerOf(pod);
    expect([card?.name, card?.image], status).toEqual([
      container,
      imageOf(pod),
    ]);
    if (status === "Running") {
      expect([second?.name, second?.image]).toEqual([
        "istio-proxy",
        imageOf(pod, "istio-proxy"),
      ]);
    }
    const messages = eventsOf(page).map(({ message }) => message);
    expect(messages.join("\n"), status).not.toContain("overview");
    expect(
      messages.find((message) => message.startsWith("Successfully assigned")),
      status,
    ).toBe(`Successfully assigned ${pod.namespace}/${pod.name} to ${pod.node}`);
    for (const message of messages.filter((one) => one.includes("image "))) {
      expect(message, status).toContain(imageOf(pod));
    }
    expect(fieldText(page, "UID"), status).toBe(uid(pod.id));
    for (const { title, logs } of findingsOf(page)) {
      expect(title, status).toContain(container);
      if (logs) expect(logs.container, status).toBe(container);
    }
  }
  const crashing = cluster.pods.find(
    (candidate) => candidate.status === "CrashLoopBackOff",
  );
  if (!crashing) throw new Error("qa has a crash loop");
  const page = opened(cluster, "", "pods", crashing.namespace, crashing.name);
  expect(
    eventsOf(page).find(({ reason }) => reason === "BackOff")?.message,
  ).toBe(
    `Back-off restarting failed container ${containerOf(crashing)} in pod ${crashing.name}_${crashing.namespace}(${uid(crashing.id)})`,
  );
});

test("a mock pod's header says where its name was generated, as its row does", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const pod = cluster.pods[0];
  if (!pod) throw new Error("prod-eu has pods");
  const page = opened(cluster, "", "pods", pod.namespace, pod.name);
  const row = generatedAt(pod.name, pod.generateName, {
    "pod-template-hash": pod.templateHash,
  });
  expect(row).not.toBeNull();
  expect(page.header.generated).toBe(row);
});

test("a mock pod's restarts are the same in its header, its first container and its finding", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  for (const status of ["Running", "CrashLoopBackOff", "Error", "Completed"]) {
    const pod = cluster.pods.find(
      (candidate) =>
        candidate.status === status &&
        candidate.lastRestart !== null &&
        (status !== "Running" || candidate.ready === candidate.containers),
    );
    if (!pod) throw new Error(`prod-eu has a ${status} pod that restarted`);
    const last = pod.lastRestart ?? 0;
    const count = Number.parseInt(pod.restarts, 10);
    const at = new Date(last).toISOString();
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const restarts = page.header.vitals.find(
      ({ label }) => label === "Restarts",
    );
    expect(restarts?.value, status).toMatchObject({ text: String(count) });
    expect(restarts?.note, status).toEqual([{ type: "ago", at }]);
    const [card] = cardsOf(page).filter(({ role }) => role !== "init");
    expect(card?.state?.restarts, status).toBe(count);
    const ended = status === "Completed" || status === "Error";
    if (ended) {
      const exited = exitOf(card?.fields ?? [], "Exited");
      expect(Date.parse(at), "it restarted before it finished").toBeLessThan(
        Date.parse(exited?.at ?? ""),
      );
      expect(exited?.how, status).toBe(
        status === "Completed" ? "code 0 · " : "code 1 · ",
      );
    }
    expect(exitOf(card?.fields ?? []), status).toEqual({
      how: "code 1 (Error) · ",
      at,
    });
    if (status === "Running" || status === "Completed" || status === "Error") {
      expect(timeOf(card?.details ?? [], "Started"), status).toBe(at);
    }
    expect(
      card?.fields.map(({ label }) => label),
      "the row says it once",
    ).toEqual(ended ? ["Exited", "Last exit"] : ["Last exit"]);
    if (status === "CrashLoopBackOff") {
      const [finding] = findingsOf(page);
      const [shown, next] = ["ago", "until"].map((type) =>
        finding?.detail.find((span) => span.type === type),
      );
      expect(said(finding?.detail ?? []), status).toBe(
        `Exited with code 1, ${String(count)} restarts, last <ago>. Next start <ago>.`,
      );
      expect(shown, status).toEqual({ type: "ago", at });
      expect(next?.type === "until" && Date.parse(next.at)).toBe(
        last + Math.min(300, 10 * 2 ** (count - 1)) * 1000,
      );
    }
  }
  for (const status of ["Pending", "ContainerCreating"]) {
    const pod = cluster.pods.find((candidate) => candidate.status === status);
    if (!pod) throw new Error(`prod-eu has a ${status} pod`);
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const restarts = page.header.vitals.find(
      ({ label }) => label === "Restarts",
    );
    expect([restarts?.value, restarts?.note], status).toEqual([
      { type: "text", text: "0" },
      [],
    ]);
    expect(
      cardsOf(page).map(({ state }) => state?.restarts ?? 0),
      status,
    ).toEqual(cardsOf(page).map(() => 0));
  }
});

test("a ContainerCreating mock pod waits in every container, and an Error one has terminated in its first", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const creating = cluster.pods.find(
    (candidate) =>
      candidate.status === "ContainerCreating" && candidate.containers >= 2,
  );
  const errored = cluster.pods.find(
    (candidate) => candidate.status === "Error" && candidate.containers >= 2,
  );
  if (!creating || !errored) throw new Error("prod-eu has both");

  const page = opened(cluster, "", "pods", creating.namespace, creating.name);
  const cards = cardsOf(page);
  expect(cards).toHaveLength(creating.containers);
  for (const card of cards) {
    expect(card.state, card.name).toEqual({
      text: "Waiting · ContainerCreating",
      tone: "neutral",
      ready: false,
      running: false,
      restarts: 0,
    });
  }
  const conditions = conditionsOf(page);
  expect(
    conditions.map(({ type, status, tone, explained }) => [
      type,
      status,
      tone,
      explained,
    ]),
  ).toEqual([
    ["PodReadyToStartContainers", "True", "success", false],
    ["Initialized", "True", "success", false],
    ["Ready", "False", "warning", false],
    ["ContainersReady", "False", "warning", false],
    ["PodScheduled", "True", "success", false],
  ]);
  const unready = section(page, "core.conditions");
  expect([unready.tone, unready.fold, said(unready.summary)]).toEqual([
    "warning",
    "folded",
    "3 of 5 ok",
  ]);
  expect(section(page, "core.containers").tone).toBeNull();
  expect(findingsOf(page)).toEqual([]);

  const failed = opened(cluster, "", "pods", errored.namespace, errored.name);
  const container = containerOf(errored);
  const [first, ...others] = cardsOf(failed);
  expect(first?.state).toMatchObject({
    text: "Terminated · Error",
    tone: "danger",
    ready: false,
    running: false,
  });
  expect(exitOf(first?.fields ?? [], "Exited")?.how).toBe("code 1 · ");
  for (const other of others) expect(other.state?.ready, other.name).toBe(true);
  const regular = cardsOf(failed).filter(({ role }) => role !== "init");
  expect(
    failed.header.vitals.find(({ label }) => label === "Ready")?.value,
  ).toMatchObject({
    text: `${String(regular.filter(({ state }) => state?.ready).length)}/${String(regular.length)}`,
  });
  const [finding] = findingsOf(failed);
  expect(finding?.title).toBe(`Container ${container} failed`);
  expect(finding?.logs?.container).toBe(container);
  expect(said(finding?.detail ?? [])).toBe("Exited with code 1 <ago>.");
  expect(failed.header.sentence).toEqual([
    { type: "text", text: `Container ${container} failed` },
  ]);
  const containers = section(failed, "core.containers");
  expect([containers.tone, said(containers.summary)]).toEqual([
    "danger",
    `${String(errored.containers)} · 1 failing`,
  ]);
});

test("a ContainerCreating mock pod's events say it was scheduled and pulls its image, and an Error pod that never restarted has no BackOff", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const creating = cluster.pods.find(
    (candidate) => candidate.status === "ContainerCreating",
  );
  const errored = cluster.pods.filter(
    (candidate) => candidate.status === "Error",
  );
  const never = errored.find((candidate) => candidate.lastRestart === null);
  const again = errored.find((candidate) => candidate.lastRestart !== null);
  if (!creating || !never || !again) throw new Error("prod-eu has all three");
  const reasons = (pod: Pod) =>
    eventsOf(opened(cluster, "", "pods", pod.namespace, pod.name)).map(
      ({ reason }) => reason,
    );

  const page = opened(cluster, "", "pods", creating.namespace, creating.name);
  expect(reasons(creating)).toEqual(["Pulling", "Scheduled"]);
  expect(eventsOf(page)[0]).toMatchObject({
    message: `Pulling image "${imageOf(creating)}"`,
    fieldPath: `spec.containers{${containerOf(creating)}}`,
  });
  const events = section(page, "core.events");
  expect([events.tone, events.fold, said(events.summary)]).toEqual([
    null,
    "folded",
    "2 events · <ago>",
  ]);

  expect(reasons(never)).toEqual(["Created", "Started", "Pulled", "Scheduled"]);
  const quiet = section(
    opened(cluster, "", "pods", never.namespace, never.name),
    "core.events",
  );
  expect([quiet.tone, quiet.fold, said(quiet.summary)]).toEqual([
    null,
    "folded",
    "4 events · <ago>",
  ]);
  expect(reasons(again)).toContain("BackOff");
});

test("a mock pod's Ready is what its row prints and what its ready cards count, in every state", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const rows = new Map(
    KINDS["/v1/pods"]?.rows(cluster, false).map((row) => [row.id, row]),
  );
  for (const status of [
    "Running",
    "CrashLoopBackOff",
    "Error",
    "ImagePullBackOff",
    "ContainerCreating",
    "Pending",
    "Completed",
  ]) {
    const pod = cluster.pods.find(
      (candidate) => candidate.status === status && candidate.containers >= 2,
    );
    if (!pod) throw new Error(`prod-eu has a ${status} pod with sidecars`);
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const cards = cardsOf(page).filter(({ role }) => role !== "init");
    const counted = `${String(cards.filter(({ state }) => state?.ready).length)}/${String(cards.length)}`;
    const shown = page.header.vitals.find(({ label }) => label === "Ready");
    expect(shown?.value, status).toMatchObject({ text: counted });
    expect(rows.get(pod.id)?.cells[1], status).toBe(counted);
  }
});

test("a crash loop's next start comes a back-off after its last exit: 10 s doubled at each restart, to 5 minutes", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const pod = cluster.pods.find(
    (candidate) => candidate.status === "CrashLoopBackOff",
  );
  const last = pod?.lastRestart;
  if (!pod || last === null || last === undefined)
    throw new Error("prod-eu has a crash loop that restarted");
  const next = (restarts: number) => {
    pod.restarts = `${String(restarts)} (30s ago)`;
    const page = opened(cluster, "", "pods", pod.namespace, pod.name);
    const [finding] = findingsOf(page);
    const until = finding?.detail.find((span) => span.type === "until");
    return until?.type === "until" ? (Date.parse(until.at) - last) / 1000 : NaN;
  };
  expect([1, 2, 3, 4, 5, 6, 7, 44].map((restarts) => next(restarts))).toEqual([
    10, 20, 40, 80, 160, 300, 300, 300,
  ]);
});

test("a mock Deployment's header prints what its row does, even where its container is named web", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const web = deployments(cluster).find(({ name }) => name.endsWith("-web"));
  if (!web) throw new Error("prod-eu has a Deployment of a web workload");
  const page = opened(cluster, "apps", "deployments", web.namespace, web.name);
  const row = KINDS["apps/v1/deployments"]
    ?.rows(cluster, false)
    .find((candidate) => candidate.cells[0] === web.name);
  const shown = new Map(
    page.header.printed.map(({ column, value }) => [column, value]),
  );
  expect([
    shown.get("Ready"),
    shown.get("Containers"),
    shown.get("Images"),
    shown.get("Selector"),
  ]).toEqual([row?.cells[1], row?.cells[5], row?.cells[6], row?.cells[7]]);
  expect(shown.get("Containers")).toBe("web");
});

test("a mock Job says its own state and moments, selector and template, and its CronJob its schedule and jobs", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const [done] = cluster.jobs;
  const cron = cluster.cronJobs.find(
    (candidate) => candidate.name === done?.owner,
  );
  if (!done || !cron) throw new Error("prod-eu has a Job of a CronJob");
  cluster.trigger(cron.namespace, cron.name, `${cron.name}-manual`, Date.now());
  const running = cluster.jobs.find(
    ({ name }) => name === `${cron.name}-manual`,
  );
  const other = cluster.cronJobs.find(({ name }) => name !== cron.name);
  if (!running || !other) throw new Error("prod-eu has more CronJobs");
  cluster.trigger(
    other.namespace,
    other.name,
    `${other.name}-paused`,
    Date.now(),
  );
  const paused = cluster.jobs.find(
    ({ name }) => name === `${other.name}-paused`,
  );
  if (!paused) throw new Error("a triggered Job");
  cluster.suspend(paused, true, Date.now());
  const row = (job: (typeof cluster.jobs)[number]) =>
    KINDS["batch/v1/jobs"]?.rows(cluster, false).find(({ id }) => id === job.id)
      ?.cells ?? [];

  for (const [job, state] of [
    [done, "complete"],
    [running, "running"],
    [paused, "suspended"],
  ] as const) {
    const page = opened(cluster, "batch", "jobs", job.namespace, job.name);
    const own = fieldsOf(page, "core.job");
    const value = (label: string) => own.find((field) => field.label === label);
    const cells = row(job);
    expect(value("Selector")?.value, state).toEqual({
      type: "code",
      text: String(cells[7]),
    });
    expect([timeOf(own, "Started"), timeOf(own, "Completed")], state).toEqual([
      job.started === null ? undefined : new Date(job.started).toISOString(),
      job.completed === null
        ? undefined
        : new Date(job.completed).toISOString(),
    ]);
    const seconds = Math.floor(
      ((job.completed ?? 0) - (job.started ?? 0)) / 1000,
    );
    expect(value("Duration")?.value ?? null, state).toEqual(
      job.completed === null
        ? null
        : {
            type: "text",
            text:
              seconds < 60
                ? `${String(seconds)}s`
                : `${String(Math.floor(seconds / 60))}m ${String(seconds % 60)}s`,
          },
    );
    expect(value("Pods")?.value, state).toEqual({
      type: "text",
      text: {
        complete: "0 active (0 ready) | 1 succeeded | 0 failed",
        running: "1 active (1 ready) | 0 succeeded | 0 failed",
        suspended: "0 active (0 ready) | 0 succeeded | 0 failed",
      }[state],
    });
    expect(
      [
        said(section(page, "core.job").summary),
        said(section(page, "core.pods").summary),
      ],
      state,
    ).toEqual(
      {
        complete: ["complete <ago>", "1 succeeded"],
        running: ["0/1 completions", "1 active"],
        suspended: ["0/1 completions", ""],
      }[state],
    );
    const conditions = page.sections.some(({ id }) => id === "core.conditions")
      ? conditionsOf(page).map(({ type, status, tone }) => [type, status, tone])
      : [];
    expect(conditions, state).toEqual(
      {
        complete: [
          ["SuccessCriteriaMet", "True", "success"],
          ["Complete", "True", "success"],
        ],
        running: [],
        suspended: [["Suspended", "True", "neutral"]],
      }[state],
    );
    const labels = section(page, "core.metadata").blocks.flatMap((block) =>
      block.type === "fields" ? block.fields : [],
    );
    expect(
      labels.find(({ label }) => label === "Labels")?.value,
      state,
    ).toMatchObject({
      type: "labels",
      labels: expect.arrayContaining([
        { key: "job-name", value: job.name },
        { key: "controller-uid", value: job.id },
      ]) as unknown,
    });
    const [card] = section(page, "core.template").blocks.flatMap((block) =>
      block.type === "containers" ? block.containers : [],
    );
    expect([card?.name, card?.image], state).toEqual([cells[5], cells[6]]);
    const reasons = eventsOf(page).map(({ reason }) => reason);
    expect(reasons, state).toEqual(
      {
        complete: ["Completed", "SuccessfulCreate"],
        running: ["SuccessfulCreate"],
        suspended: ["Suspended", "SuccessfulDelete", "SuccessfulCreate"],
      }[state],
    );
  }

  const next = {
    ...done,
    id: `${done.id}-next`,
    name: `${done.name}-next`,
    completed: null,
    created: done.created + 60_000,
    started: done.created + 60_000,
  };
  cluster.jobs.push(next);
  const first = opened(cluster, "batch", "cronjobs", cron.namespace, cron.name);
  const own = fieldsOf(first, "core.cronjob");
  const value = (label: string) => own.find((field) => field.label === label);
  expect(value("Schedule")?.value).toEqual({
    type: "code",
    text: cron.schedule,
  });
  expect(value("Suspend")?.value).toEqual({ type: "text", text: "false" });
  expect(timeOf(own, "Last schedule")).toBe(
    new Date(cron.lastSchedule).toISOString(),
  );
  expect(timeOf(own, "Last success")).toBe(
    new Date(done.completed ?? 0).toISOString(),
  );
  expect(value("Active jobs")?.value).toMatchObject({
    type: "list",
    items: [{ type: "link", target: { kind: "Job", name: next.name } }],
  });
  expect(
    KINDS["batch/v1/cronjobs"]
      ?.rows(cluster, false)
      .find(({ id }) => id === cron.id)?.cells[4],
  ).toBe(1);
  expect(said(section(first, "core.cronjob").summary)).toBe(
    `${cron.schedule} · last run <ago>`,
  );
  expect(said(section(first, "core.jobs").summary)).toBe("1 active");
  const names = eventsOf(first).map(({ message }) => message);
  expect(names).toContain(`Created job ${done.name}`);
  expect(names).toContain(
    `Saw completed job: ${done.name}, condition: Complete`,
  );
  expect(names).toContain(`Created job ${next.name}`);
  expect(names).not.toContain(`Created job ${running.name}`);
  expect(names.join("\n")).not.toContain("report-");

  cluster.suspend(other, true, Date.now());
  const stopped = fieldsOf(
    opened(cluster, "batch", "cronjobs", other.namespace, other.name),
    "core.cronjob",
  );
  expect(stopped.find(({ label }) => label === "Suspend")?.value).toEqual({
    type: "toned",
    text: "true",
    tone: "warning",
  });
});

test("a mock CronJob counts and lists the Jobs its schedule made, and says it saw one it did not make", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const [done] = cluster.jobs;
  const cron = cluster.cronJobs.find(({ name }) => name === done?.owner);
  if (!done || !cron) throw new Error("prod-eu has a Job of a CronJob");
  const manual = `${cron.name}-manual`;
  cluster.trigger(cron.namespace, cron.name, manual, Date.now());
  const page = opened(cluster, "batch", "cronjobs", cron.namespace, cron.name);

  const active = fieldsOf(page, "core.cronjob").find(
    ({ label }) => label === "Active jobs",
  );
  expect(active?.value).toEqual({ type: "text", text: "none" });
  expect(said(section(page, "core.jobs").summary)).toBe("");
  expect(
    KINDS["batch/v1/cronjobs"]
      ?.rows(cluster, false)
      .find(({ id }) => id === cron.id)?.cells[4],
  ).toBe(0);

  const events = eventsOf(page);
  expect(
    events.filter(({ message }) => message.includes(manual)),
  ).toMatchObject([
    {
      type: "Warning",
      reason: "UnexpectedJob",
      message: `Saw a job that the controller did not create or forgot: ${manual}`,
      source: "cronjob-controller",
    },
  ]);
  const shown = section(page, "core.events");
  expect([shown.tone, shown.fold, said(shown.summary)]).toEqual([
    "warning",
    "open",
    "1 warning · UnexpectedJob",
  ]);
});

test("a mock Job suspended after it ran says when, and a resumed one keeps its Suspended condition False", () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const [cron] = cluster.cronJobs;
  if (!cron) throw new Error("prod-eu has a CronJob");
  const made = Date.now();
  cluster.trigger(cron.namespace, cron.name, "run", made);
  const job = cluster.jobs.find(({ name }) => name === "run");
  if (!job) throw new Error("a triggered Job");
  const stopped = made + 60_000;
  const resumed = made + 120_000;
  const at = (moment: number) => new Date(moment).toISOString();
  const history = (page: Overview) =>
    eventsOf(page).map(({ reason, message, last }) => [reason, message, last]);

  cluster.suspend(job, true, stopped);
  const suspended = opened(cluster, "batch", "jobs", job.namespace, job.name);
  expect(
    conditionsOf(suspended).map(({ status, reason, lastTransition }) => [
      status,
      reason,
      lastTransition,
    ]),
  ).toEqual([["True", "JobSuspended", at(stopped)]]);
  const [first] = history(suspended).slice(-1);
  const pod = String(first?.[1]).replace("Created pod: ", "");
  expect(history(suspended)).toEqual([
    ["Suspended", "Job suspended", at(stopped)],
    ["SuccessfulDelete", `Deleted pod: ${pod}`, at(stopped)],
    ["SuccessfulCreate", `Created pod: ${pod}`, at(made)],
  ]);

  cluster.suspend(job, false, resumed);
  const running = opened(cluster, "batch", "jobs", job.namespace, job.name);
  expect(
    conditionsOf(running).map(({ status, reason, lastTransition }) => [
      status,
      reason,
      lastTransition,
    ]),
  ).toEqual([["False", "JobResumed", at(resumed)]]);
  expect(history(running).map(([reason]) => reason)).toEqual([
    "Resumed",
    "SuccessfulCreate",
    "Suspended",
    "SuccessfulDelete",
    "SuccessfulCreate",
  ]);
  expect(history(running)[0]).toEqual(["Resumed", "Job resumed", at(resumed)]);
  expect(history(running)[1]?.[1]).not.toBe(`Created pod: ${pod}`);
});

test("a mock node's body says what its header does, and a NotReady or cordoned one carries its finding", async () => {
  const cluster = new Cluster("prod-eu", 5000, Date.now());
  const find = (status: string) =>
    cluster.nodes.find((n) => n.status === status);
  const ready = find("Ready");
  const down = find("NotReady");
  const cordoned = find("Ready,SchedulingDisabled");
  if (!ready || !down || !cordoned) throw new Error("prod-eu has all three");
  for (const node of [ready, down, cordoned]) {
    const batch = await described("nodes", "", "", node.name);
    const header = batch.overview?.header;
    const pods = header?.vitals.find((vital) => vital.label === "Pods");
    const running = pods?.value.type === "text" ? pods.value.text : "";
    expect(said(sectionOf(batch, "core.pods").summary), node.name).toBe(
      `${running} pods`,
    );
    const kubelet = header?.vitals.find((vital) => vital.label === "Kubelet");
    const version = kubelet?.value.type === "text" ? kubelet.value.text : "";
    expect(version).not.toBe("");
    const rows = sectionOf(batch, "core.system").blocks.flatMap((block) =>
      block.type === "fields" ? block.fields : [],
    );
    expect(rows.find((field) => field.label === "Kubelet")?.value).toEqual({
      type: "text",
      text: version,
    });
    expect(said(sectionOf(batch, "core.system").summary)).toBe(
      `kubelet ${version}`,
    );
    expect(near(header?.created, node.created)).toBe(true);
  }

  const unreachable = await described("nodes", "", "", down.name);
  const first = unreachable.overview?.sections[0];
  expect(first?.id).toBe("core.diagnostics");
  const [diagnostics] = first?.blocks ?? [];
  if (diagnostics?.type !== "diagnostics") throw new Error("diagnostics");
  expect(diagnostics.findings.map(({ title }) => title)).toEqual([
    "The node is not ready",
  ]);
  expect(said(unreachable.overview?.header.sentence ?? [])).toBe(
    "The node is not ready",
  );
  const conditions = sectionOf(unreachable, "core.conditions");
  expect([conditions.tone, conditions.fold, said(conditions.summary)]).toEqual([
    "warning",
    "folded",
    "3 of 4 ok",
  ]);

  const held = await described("nodes", "", "", cordoned.name);
  expect(held.overview?.sections[0]?.id).toBe("core.diagnostics");
  expect(said(held.overview?.header.sentence ?? [])).toBe(
    "The node is cordoned",
  );
  const taints = sectionOf(held, "core.taints");
  expect([taints.tone, said(taints.summary)]).toEqual([
    "warning",
    "The node is cordoned",
  ]);
  const marks = taints.blocks.flatMap((block) =>
    block.type === "fields" ? block.fields : [],
  );
  expect(marks.find((field) => field.label === "Unschedulable")?.value).toEqual(
    { type: "toned", text: "true", tone: "warning" },
  );

  const healthy = await described("nodes", "", "", ready.name);
  expect(healthy.overview?.sections[0]?.id).not.toBe("core.diagnostics");
});

async function read(
  backend: ReturnType<typeof createMockBackend>,
  q: ListQuery,
  rows: number,
) {
  const answer = backend.invoke("list_query", { query: q, rows });
  await vi.advanceTimersByTimeAsync(0);
  return answer;
}

async function listed(scenario: MockScenario, q: ListQuery, rows: number) {
  const view = new ListView(
    createMockBackend(scenario, "us", 0),
    createFrames(),
    q,
  );
  const stop = view.subscribe(() => undefined);
  view.setWindow(0, rows);
  await vi.advanceTimersByTimeAsync(3000);
  const snapshot = view.getSnapshot();
  stop();
  view.close();
  return snapshot;
}

test.each([
  "live",
  "forbidden",
  "rbacNamespaces",
  "partsQueued",
  "unauthorized",
] as const)(
  "a list read once answers what the list of its query shows once it has settled, under %s",
  async (scenario) => {
    const q = query({
      sort: { column: "Name", descending: true },
      countBy: "Status",
    });
    const answer = await read(createMockBackend(scenario, "us", 0), q, 4);
    const snapshot = await listed(scenario, q, 4);
    expect(answer.rows.map(({ id }) => id)).toEqual(snapshot.ids);
    expect(answer.total).toBe(snapshot.total);
    expect(answer.counts ?? []).toEqual(snapshot.counts);
    expect(answer.status).toEqual(snapshot.status);
    expect(answer.parts).toEqual(snapshot.parts);
    for (const [at, { name }] of answer.columns.entries()) {
      const held = snapshot.columns.findIndex((column) => column.name === name);
      expect(held, name).toBeGreaterThanOrEqual(0);
      for (const row of answer.rows) {
        expect(row.cells[at], name).toEqual(
          snapshot.rows.get(row.id)?.cells[held],
        );
      }
    }
  },
);

test("a list read once has the first rows of the query's order, the total and no metric columns", async () => {
  const backend = createMockBackend();
  const all = await read(
    backend,
    query({ sort: { column: "Name", descending: false } }),
    10_000,
  );
  expect(all.rows.length).toBe(all.total);
  const names = all.columns.map(({ name }) => name);
  expect(names).not.toContain("CPU");
  expect(names).not.toContain("Memory");
  const first = await read(
    backend,
    query({ sort: { column: "Name", descending: false } }),
    3,
  );
  expect(first.rows.map(({ id }) => id)).toEqual(
    all.rows.slice(0, 3).map(({ id }) => id),
  );
  expect(first.total).toBe(all.total);
  const empty = await read(backend, query(), 0);
  expect([empty.rows.length, empty.total]).toEqual([0, all.total]);
});

test("a list read once leaves its upstream synced, so the list a person opens next is ready", async () => {
  const cold = await open("live", query(), createMockBackend("live"));
  await cold.window(0, 5);
  expect(cold.batches[0]?.status.state).toBe("connecting");

  const backend = createMockBackend("live");
  await read(backend, query(), 5);
  const warm = await open("live", query(), backend);
  await warm.window(0, 5);
  expect(warm.batches[0]?.status.state).toBe("ready");
});

test("a list read once is refused as a list is, for a text that does not parse and a kind the mock does not serve", async () => {
  const backend = createMockBackend();
  const bad = expect(
    backend.invoke("list_query", { query: query({ text: "/(/" }), rows: 1 }),
  ).rejects.toMatchObject({ code: "filter.invalid-regex" });
  await vi.advanceTimersByTimeAsync(0);
  await bad;
  const unserved = expect(
    backend.invoke("list_query", {
      query: query({ gvr: { group: "", version: "v1", resource: "widgets" } }),
      rows: 1,
    }),
  ).rejects.toMatchObject({ code: "apply.kind-not-served" });
  await vi.advanceTimersByTimeAsync(0);
  await unserved;
});
