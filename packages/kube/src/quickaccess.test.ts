import { act } from "@testing-library/react";
import { describe, expect, test, vi } from "vitest";
import {
  IpcError,
  listQuery,
  type Attention,
  type ListedRows,
  type Resource,
} from "@twigo/protocol";
import {
  attention,
  cause,
  context,
  createFake,
  extensions,
  podRow,
  POD_COLUMNS,
  RESOURCES,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { QuickAccessContext, QuickPickItem } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { cellTone } from "./columns";
import { DEPLOYMENTS, kindIcon, PODS } from "./kinds";
import { spoken, used } from "../test/fake";
import { registerKube } from "./register";
import { namespacesOf } from "./quickaccess";
import { listUri, objectUri } from "./uri";

const NOWHERE: QuickAccessContext = { lookup: () => undefined };
const opening = (): QuickAccessContext => ({ lookup: () => undefined });
const DISCOVERY: readonly Resource[] = RESOURCES;

const NAMESPACES = [
  "payments",
  "checkout",
  "search",
  "ledger",
  "notify",
  "platform",
  "monitoring",
  "ingress-nginx",
  "auth",
  "batch",
  "default",
  "kube-system",
];

const AUTH_PODS = [
  podRow("auth-api-1a4uyl1-r2bkk", { namespace: "auth" }),
  podRow("auth-api-1a4uyl1-xk2m9", {
    namespace: "auth",
    status: "CrashLoopBackOff",
  }),
  podRow("auth-api-1a4uyl1-p7d3w", { namespace: "auth", status: "Pending" }),
  podRow("auth-api-1a4uyl1-b9q8z", {
    namespace: "auth",
    status: "ContainerCreating",
  }),
];

const LEDGER_POD = podRow("ledger-api-5c8f7-t2j4n", { namespace: "ledger" });

function listed(rows: ListedRows["rows"], rest: Partial<ListedRows> = {}) {
  return {
    total: rows.length,
    columns: [...POD_COLUMNS],
    rows: [...rows],
    counts: null,
    status: { state: "ready" },
    parts: { count: 1, unready: [], omitted: 0 },
    ...rest,
  } satisfies ListedRows;
}

function scripted(): FakeBackend {
  const fake = createFake();
  fake.contexts(context("staging"), context("kind-local", { color: "blue" }));
  fake.reply("cluster_version", { gitVersion: "v1.33.4" });
  fake.reply("namespaces_list", NAMESPACES);
  fake.reply("list_query", () => listed(AUTH_PODS));
  fake.reply("attention_query", () => attention());
  return fake;
}

async function kube(fake: FakeBackend = scripted()) {
  const workbench = await testWorkbench(fake);
  registerKube(workbench);
  const run = async (value: string, context = opening()) => {
    const resolved = workbench.quickAccess.resolve(value);
    if (!resolved) throw new Error(`no provider for ${value}`);
    const items = await resolved.provider.items(resolved.filter, context);
    return {
      items,
      provider: resolved.provider,
      accept: (index = 0, side = false) => {
        const item = items[index];
        if (!item) throw new Error(`no item ${String(index)}`);
        return act(() =>
          resolved.provider.accept(item, resolved.filter, NOWHERE, { side }),
        );
      },
    };
  };
  return { fake, workbench, run };
}

describe("the k9s grammar", () => {
  test.each([
    ["po payments", "Pods", "in payments"],
    [
      "po payments /api app=web tier!=db @prod-eu",
      "Pods",
      "in payments /api app=web,tier!=db @prod-eu",
    ],
    ["  deploy   /web ", "Deployments", "/web"],
  ])("%s", async (input, label, description) => {
    const { run } = await kube();
    const { items } = await run(`:${input}`);
    expect(items).toMatchObject([{ label, description }]);
  });

  test("an empty query lists every resource", async () => {
    const { run } = await kube();
    const { items } = await run(":  ");
    expect(items).toHaveLength(DISCOVERY.length + 1);
  });

  test.each([
    ["po", "Pods"],
    ["pod", "Pods"],
    ["Pod", "Pods"],
    ["deploy", "Deployments"],
    ["ev", "Events"],
    ["crd", "Custom Resource Definitions"],
    ["netpol", "Network Policies"],
  ])("%s names %s on recorded discovery", async (name, label) => {
    const { run } = await kube();
    const { items } = await run(`:${name} payments`);
    expect(items).toMatchObject([{ label }]);
  });
});

test(": suggests resources while the name is typed", async () => {
  const { run } = await kube();
  const { items } = await run(":deplo");
  expect(items[0]).toMatchObject({
    label: "Deployments",
    matches: [{ start: 0, end: 5 }],
    description: "deploy · deployments",
  });
});

test(": calls a kind as an extension places it, and finds it by that title and by its own name", async () => {
  const simulation = used("simulation", [
    spoken("kwok.x-k8s.io", "Stage", "stages", {
      group: "Simulation",
      title: "Scenes",
    }),
  ]);
  const { fake, run } = await kube();
  const { provider, items } = await run(":stag");
  expect(items[0]).toMatchObject({ label: "Stages" });
  const changed = vi.fn();
  provider.changes?.subscribe(changed);
  fake.stream("extensions_watch").push(extensions(simulation));
  await vi.waitFor(() => {
    expect(changed).toHaveBeenCalled();
  });
  expect((await run(":stag")).items[0]).toMatchObject({ label: "Scenes" });
  expect((await run(":scen")).items[0]).toMatchObject({
    label: "Scenes",
    matches: [{ start: 0, end: 4 }],
  });
  expect((await run(":scenes payments")).items).toMatchObject([
    { label: "Scenes", description: "in payments" },
  ]);
  expect((await run(":stage payments")).items).toMatchObject([
    { label: "Scenes" },
  ]);
  expect((await run(":  ")).items).toContainEqual(
    expect.objectContaining({ label: "Scenes" }),
  );
});

test(": opens the list that the query names", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const query = await run(":po payments /api app=web");
  expect(query.items).toMatchObject([
    { label: "Pods", description: "in payments /api app=web" },
  ]);
  await query.accept();
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/v1/pods?ns=payments&q=api&l=app%3Dweb",
    { side: false },
  );
});

test(":helm opens the list of releases, with the namespace and text words of any list, and has no label word", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const query = await run(":helm payments /api");
  expect(query.items).toMatchObject([
    { label: "Helm Releases", description: "in payments /api" },
  ]);
  await query.accept();
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/helm-list?ns=payments&q=api",
    {
      side: false,
    },
  );
  expect((await run(":helm payments app=web")).items).toEqual([]);
});

test.each([
  ["payments", ["payments"]],
  ["payments,auth", ["payments", "auth"]],
  ["payments,", ["payments"]],
  ["all", []],
  ["payments,all", undefined],
  ["all,payments", undefined],
  ["Payments", undefined],
  ["a/b", undefined],
  ["-a", undefined],
  [",", undefined],
])(": the word %s names the namespaces %j", (word, namespaces) => {
  expect(namespacesOf(word)).toEqual(namespaces);
});

test(": several namespaces split on commas, described as typed and opened as one sorted list", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const query = await run(":po payments,auth,payments");
  expect(query.items).toMatchObject([
    { label: "Pods", description: "in payments, auth, payments" },
  ]);
  await query.accept();
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/v1/pods?ns=auth%2Cpayments",
    { side: false },
  );
});

test(": all opens every namespace, and a word that is no namespace gives nothing to open", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const all = await run(":po all");
  expect(all.items).toMatchObject([{ description: "in all" }]);
  await all.accept();
  expect(open).toHaveBeenCalledWith("twigo://prod-eu/list/v1/pods", {
    side: false,
  });

  for (const word of ["Payments", "a/b", "payments,all"]) {
    const asked = await run(`:po ${word}`);
    expect(asked.items).toEqual([]);
  }
});

test(": with @context opens that context's space first", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  await (await run(":deploy @kind-local")).accept();
  expect(workbench.spaces.active?.id).toBe("kind-local");
  expect(open).toHaveBeenCalledWith(
    "twigo://kind-local/list/apps/v1/deployments",
    { side: false },
  );
});

test(": a row that names another space's context leads with its tile, and one that names the space shown, or no context, has none", async () => {
  const { workbench, run } = await kube();
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  const [elsewhere] = (await run(":deploy payments @kind-local")).items;
  expect(elsewhere?.tile).toEqual({ name: "kind-local", color: "blue" });
  expect(elsewhere?.description).toBe("in payments @kind-local");
  expect((await run(":deploy @prod-eu")).items[0]?.tile).toBeUndefined();
  expect((await run(":deploy payments")).items[0]?.tile).toBeUndefined();
  expect(
    (await run(":deploy payments @nowhere")).items[0]?.tile,
  ).toBeUndefined();
});

test("an unknown resource gives nothing to open", async () => {
  const { run } = await kube();
  expect((await run(":gizmos payments")).items).toEqual([]);
});

test("ns lists all namespaces, the current ones ticked under Selected, then the others, and says all namespaces is the current scope when it is", async () => {
  const { workbench, run } = await kube();
  expect((await run("ns ")).items[0]).toMatchObject({
    label: "All namespaces",
    description: "current",
  });
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["auth", "payments"],
  }));
  const [all, ...rest] = (await run("ns ")).items;
  expect(all).toMatchObject({
    id: "all namespaces",
    label: "All namespaces",
    description: "new namespaces join",
  });
  expect(all?.checked).toBeUndefined();
  expect(
    rest
      .slice(0, 2)
      .map(({ label, checked, group }) => [label, checked, group]),
  ).toEqual([
    ["auth", true, "Selected"],
    ["payments", true, "Selected"],
  ]);
  const others = rest.slice(2);
  expect(others.length).toBeGreaterThan(8);
  expect(
    others.every(
      ({ checked, group }) => checked === false && group === "Namespaces",
    ),
  ).toBe(true);
  expect(others.map((item) => item.label)).not.toContain("payments");
});

test("ns ranks every namespace the filter matches by its score, ticked or not, with no heading and All namespaces after them", async () => {
  const { workbench, run } = await kube();
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["payments", "search"],
  }));
  const { items } = await run("ns c");
  const labels = items.map(({ label }) => label);
  expect(labels[0]).toBe("checkout");
  expect(labels.indexOf("batch")).toBeLessThan(labels.indexOf("search"));
  expect(labels[labels.length - 1]).toBe("All namespaces");
  expect(items.every(({ group }) => group === undefined)).toBe(true);
  expect(items.find(({ label }) => label === "search")?.checked).toBe(true);
});

test("ns takes a row alone, or the ticked set sorted, and none ticked or the All row is every namespace", async () => {
  const { workbench, run } = await kube();
  const scope = () => workbench.spaces.state("prod-eu").namespaces;
  const payments = await run("ns paym");
  expect(payments.items.map((item) => item.label)).toEqual(["payments"]);
  await payments.accept();
  expect(scope()).toEqual(["payments"]);

  const provider = workbench.quickAccess.resolve("ns ")?.provider;
  if (!provider?.acceptChecked) throw new Error("no ticked set");
  await act(() => provider.acceptChecked?.(["search", "auth", "search"]));
  expect(scope()).toEqual(["auth", "search"]);

  await act(() => provider.acceptChecked?.([]));
  expect(scope()).toEqual([]);

  await payments.accept();
  const all = await run("ns ");
  await all.accept(0);
  expect(scope()).toEqual([]);
});

test("ns says in words what the ticked set is", async () => {
  const { workbench } = await kube();
  const words = workbench.quickAccess.resolve("ns ")?.provider.checkedWords;
  expect([0, 1, 3].map((count) => words?.(count))).toEqual([
    "all namespaces",
    "1 namespace",
    "3 namespaces",
  ]);
});

test("ns asks for the namespaces once an opening, whatever is typed", async () => {
  const { fake, run } = await kube();
  const here = opening();
  for (const typed of ["ns ", "ns p", "ns pa", "ns pay"]) {
    await run(typed, here);
  }
  const asked = () => fake.requests("namespaces_list");
  expect(asked()).toHaveLength(1);
  await run("ns ", opening());
  expect(asked()).toHaveLength(2);
});

test("ns offers the current namespaces ticked and a typed name where namespaces may not be listed", async () => {
  const { fake, workbench } = await kube();
  fake.refuse("namespaces_list", "server.forbidden");
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["team-a"],
  }));
  const rows = async (typed: string) => {
    const resolved = workbench.quickAccess.resolve(`ns ${typed}`);
    if (!resolved) throw new Error("no ns provider");
    const items = await resolved.provider.items(resolved.filter, opening());
    return items.map(({ label, checked, description }) => [
      label,
      checked,
      description,
    ]);
  };
  expect(await rows("")).toEqual([
    ["All namespaces", undefined, "new namespaces join"],
    ["team-a", true, undefined],
  ]);
  expect(await rows("team-b")).toEqual([
    ["team-b", false, "you may not list namespaces"],
  ]);
  expect(await rows("team-a")).toEqual([["team-a", true, undefined]]);

  for (const invalid of ["Team A", "a/b", "-a"]) {
    expect((await rows(invalid)).map(([label]) => label)).not.toContain(
      invalid,
    );
  }
});

test("no prefix finds pods by name and opens the pick's list with its details", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const found = await run("auth-api-1a4");
  expect(found.items.map((item) => item.label)).toEqual(
    AUTH_PODS.map(({ cells }) => cells[0]),
  );
  const [first] = found.items;
  await found.accept();
  expect(open).toHaveBeenCalledWith(
    `twigo://prod-eu/list/v1/pods?q=${first?.label ?? ""}`,
    { preview: true, side: false },
  );
});

test("no prefix opens the pick of an earlier query that resolved first", async () => {
  const { workbench } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const provider = workbench.quickAccess.resolve("auth")?.provider;
  if (!provider) throw new Error("no provider");
  const [auth] = await Promise.all([
    provider.items("auth-api-1a4", NOWHERE),
    provider.items("ledger", NOWHERE),
  ]);
  const [first] = auth;
  if (!first) throw new Error("no auth pods");
  await act(() => provider.accept(first, "auth-api-1a4", NOWHERE));
  expect(open).toHaveBeenCalledWith(
    `twigo://prod-eu/list/v1/pods?q=${first.label}`,
    { preview: true, side: false },
  );
});

test(": opens a list to the side", async () => {
  const { workbench, run } = await kube();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const query = await run(":deploy");
  expect(query.provider).toMatchObject({ hint: "Lists", toSide: true });
  await query.accept(0, true);
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/apps/v1/deployments",
    {
      side: true,
    },
  );
});

test("no prefix shows a pod's kind, namespace, what matched and only an abnormal status, in its tone", async () => {
  const { run } = await kube();
  const { items } = await run("auth-api");
  expect(items.length).toBeGreaterThan(0);
  for (const item of items) {
    expect(item).toMatchObject({
      group: "Pods",
      kind: "Pod",
      description: "auth",
      matches: [{ start: 0, end: 8 }],
    });
    expect(item.icon).toBeDefined();
    if (item.state) {
      expect(item.state.tone).toBe(cellTone(PODS, "Status", item.state.label));
    }
  }
  expect(items.some((item) => item.state?.tone === "error")).toBe(true);
  expect(items.some((item) => item.state?.tone === "warn")).toBe(true);
  expect(items.some((item) => item.state === undefined)).toBe(true);
  expect(
    items.find((item) => item.state?.label === "ContainerCreating")?.state
      ?.pulse,
  ).toBe(true);
  const upper = await run("AUTH-API");
  expect(upper.items.length).toBe(items.length);
  expect(upper.items[0]?.matches).toEqual([{ start: 0, end: 8 }]);
});

const DEPLOYMENT = objectUri({
  space: "prod-eu",
  gvr: { group: "apps", version: "v1", resource: "deployments" },
  namespace: "auth",
  name: "auth-api",
});
const CONFIG = objectUri({
  space: "prod-eu",
  gvr: { group: "", version: "v1", resource: "configmaps" },
  namespace: "auth",
  name: "auth-api-config",
});
const LIST = listUri({ space: "prod-eu", gvr: PODS, namespaces: ["auth"] });

async function withRecent() {
  const tools = await kube();
  await tools.run(":");
  tools.workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    recent: [
      { uri: CONFIG, title: "auth-api-config" },
      { uri: LIST, title: "Pods" },
      { uri: DEPLOYMENT, title: "auth-api" },
    ],
  }));
  return tools;
}

const CRASHING = cause({
  pods: ["checkout-api-4-1", "checkout-api-4-0"].map((name) => ({
    group: "",
    version: "v1",
    kind: "Pod",
    namespace: "payments",
    name,
  })),
});

const SHORT = cause({
  workload: { ...CRASHING.workload, name: "web" },
  finding: {
    ...cause().finding,
    tone: "warning",
    title: "web is short of ready",
  },
  failing: 0,
});

const TOTALS: Readonly<Record<string, number>> = {
  nodes: 6,
  pods: 5000,
  deployments: 12,
  events: 400,
};

function counting(fake: FakeBackend) {
  fake.reply("list_query", ({ query }) =>
    listed([], { total: TOTALS[query.gvr.resource] ?? 0 }),
  );
}

test("no prefix with the field empty shows what needs attention, then the recent editors, then the lists the home counts with their totals and their k9s words", async () => {
  const { fake, run } = await withRecent();
  fake.reply("attention_query", () =>
    attention({ total: 2, causes: [CRASHING, SHORT] }),
  );
  counting(fake);
  const all = await run("");
  const groups = [...new Set(all.items.map((item) => item.group))];
  expect(groups).toEqual(["Needs attention", "Recent", "Lists"]);
  const group = (name: string) =>
    all.items.filter((item) => item.group === name);
  expect(group("Needs attention")).toMatchObject([
    {
      label: "checkout-api can't start on revision 4",
      description: "payments",
      kind: "Deployment",
      state: { tone: "error", label: "2 failing" },
    },
    { label: "checkout-api-4-1", description: "payments", kind: "Pod" },
    { label: "checkout-api-4-0", description: "payments", kind: "Pod" },
    {
      label: "web is short of ready",
      description: "payments",
      kind: "Deployment",
      iconTone: "warn",
    },
  ]);
  expect(group("Recent")).toMatchObject([
    { label: "auth-api-config", description: "auth", kind: "ConfigMap" },
    { label: "Pods", description: "auth", kind: "List" },
    { label: "auth-api", description: "auth", kind: "Deployment" },
  ]);
  expect(group("Lists")).toMatchObject([
    { label: "Nodes", description: "6 · :no" },
    { label: "Pods", description: "5,000 · :po" },
    { label: "Deployments", description: "12 · :deploy" },
    { label: "Events", description: "400 · :ev" },
  ]);
  expect(all.items.every((item) => item.group !== "Pods")).toBe(true);
});

test("with the field empty it asks Rust for the causes of the space's namespaces and for each list's total without a row, and reads no pod by name", async () => {
  const { fake, workbench, run } = await kube();
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["auth", "ledger"],
  }));
  counting(fake);
  await run("  ");
  expect(fake.requests("attention_query")).toEqual([
    { space: "prod-eu", namespaces: ["auth", "ledger"] },
  ]);
  const queries = fake.requests("list_query");
  expect(queries.map(({ query }) => query.gvr.resource)).toEqual([
    "nodes",
    "pods",
    "deployments",
    "events",
  ]);
  for (const { query, rows } of queries) {
    expect(rows).toBe(0);
    expect(query.namespaces).toEqual(["auth", "ledger"]);
    expect(query.text).toBeNull();
  }
});

test("typing reads the pods by name and asks nothing of the attention", async () => {
  const { fake, run } = await kube();
  await run("auth-api");
  expect(fake.requests("attention_query")).toEqual([]);
  expect(fake.requests("list_query")).toHaveLength(1);
});

test("with the field empty a Deployment made again under its name while the old one's pods fail is a row of its own, and no two rows share an id", async () => {
  const { fake, run } = await kube();
  const before = { ...CRASHING, uid: "uid-before" };
  const again = {
    ...SHORT,
    uid: "uid-again",
    workload: CRASHING.workload,
    finding: { ...SHORT.finding, title: "checkout-api is short of ready" },
  };
  fake.reply("attention_query", () =>
    attention({ total: 2, causes: [before, again] }),
  );
  counting(fake);
  const { items } = await run("");
  const needing = items.filter((item) => item.group === "Needs attention");
  expect(needing.map((item) => item.label)).toEqual([
    "checkout-api can't start on revision 4",
    "checkout-api-4-1",
    "checkout-api-4-0",
    "checkout-api is short of ready",
  ]);
  const ids = needing.map((item) => item.id);
  expect(new Set(ids).size).toBe(ids.length);
});

test("with the field empty the first five causes show, and a cause or a pod opens its object, a list its list, to the side with ⌘↵", async () => {
  const { fake, workbench, run } = await kube();
  const many = Array.from({ length: 7 }, (_, at) => ({
    ...SHORT,
    uid: `uid-web-${String(at)}`,
    workload: { ...SHORT.workload, name: `web-${String(at)}` },
  }));
  fake.reply("attention_query", () =>
    attention({ total: 8, causes: [CRASHING, ...many] }),
  );
  counting(fake);
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const { items, accept } = await run("");
  expect(
    items
      .filter((item) => item.group === "Needs attention" && item.kind !== "Pod")
      .map((item) => item.label),
  ).toEqual([
    "checkout-api can't start on revision 4",
    "web is short of ready",
    "web is short of ready",
    "web is short of ready",
    "web is short of ready",
  ]);
  await accept(0);
  expect(open).toHaveBeenLastCalledWith(
    "twigo://prod-eu/object/apps/v1/deployments/payments/checkout-api",
    { side: false },
  );
  await accept(1, true);
  expect(open).toHaveBeenLastCalledWith(
    "twigo://prod-eu/object//v1/pods/payments/checkout-api-4-1",
    { side: true },
  );
  const pods = items.findIndex((item) => item.label === "Pods");
  await accept(pods);
  expect(open).toHaveBeenLastCalledWith("twigo://prod-eu/list/v1/pods", {
    side: false,
  });
});

test("with the field empty a refused attention says why among its rows, and a list whose total cannot be had shows its word alone", async () => {
  const { fake, run } = await kube();
  fake.refuse("attention_query", "server.forbidden");
  fake.reply("list_query", ({ query }) => {
    if (query.gvr.resource === "pods")
      throw new IpcError("server.forbidden", "You may not list pods.");
    return listed([], { total: 12 });
  });
  const { items } = await run("");
  expect(items[0]).toMatchObject({
    group: "Needs attention",
    disabled: true,
    code: "server.forbidden",
  });
  const lists = items.filter((item) => item.group === "Lists");
  expect(lists.map((item) => [item.label, item.description])).toEqual([
    ["Nodes", "12 · :no"],
    ["Pods", ":po"],
    ["Deployments", "12 · :deploy"],
    ["Events", "12 · :ev"],
  ]);
});

test("with the field empty and the pods refused in some namespaces, a row after the causes names them", async () => {
  const { fake, run } = await kube();
  fake.reply("attention_query", () =>
    attention({
      joined: {
        state: "refusedIn",
        namespaces: ["ledger", "search"],
        error: new IpcError("server.forbidden", "You may not list pods."),
      },
      total: 1,
      causes: [CRASHING],
    }),
  );
  counting(fake);
  const { items } = await run("");
  const needing = items.filter((item) => item.group === "Needs attention");
  expect(needing[needing.length - 1]).toMatchObject({
    label:
      "Failing pods of ledger, search are not listed: You may not list pods.",
    code: "server.forbidden",
    disabled: true,
  });
  expect(needing[0]).toMatchObject({
    label: "checkout-api can't start on revision 4",
  });
});

test("with the field empty opened before discovery came, the lists and the causes' icons wait for it", async () => {
  const fake = scripted();
  fake.reply("resources_watch", () => null);
  counting(fake);
  fake.reply("attention_query", () =>
    attention({ total: 1, causes: [CRASHING] }),
  );
  const { workbench } = await kube(fake);
  const resolved = workbench.quickAccess.resolve("");
  if (!resolved) throw new Error("no provider");
  const asked = resolved.provider.items("", opening());
  act(() => {
    fake.stream("resources_watch").push({
      state: "ready",
      cluster: "https://prod-eu.example:6443",
      resources: [...DISCOVERY],
    });
  });
  const items = await asked;
  expect(
    items.filter((item) => item.group === "Lists").map((item) => item.label),
  ).toEqual(["Nodes", "Pods", "Deployments", "Events"]);
  expect(items.find((item) => item.group === "Needs attention")?.icon).toBe(
    kindIcon(DEPLOYMENTS),
  );
});

test("with the field empty and discovery that does not come, the causes are asked for at once and the answer follows after 3 s, with them and the recent editors but not the lists", async () => {
  const fake = scripted();
  fake.reply("resources_watch", () => null);
  counting(fake);
  fake.reply("attention_query", () =>
    attention({ total: 1, causes: [CRASHING] }),
  );
  const { workbench } = await kube(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    recent: [{ uri: DEPLOYMENT, title: "auth-api" }],
  }));
  const resolved = workbench.quickAccess.resolve("");
  if (!resolved) throw new Error("no provider");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    let items: readonly QuickPickItem[] | undefined;
    void Promise.resolve(resolved.provider.items("", opening())).then(
      (answer) => {
        items = answer;
      },
    );
    await vi.advanceTimersByTimeAsync(2_900);
    expect(fake.requests("attention_query")).toHaveLength(1);
    expect(items).toBeUndefined();
    await vi.advanceTimersByTimeAsync(100);
    expect(items?.map((item) => [item.group, item.label])).toEqual([
      ["Needs attention", "checkout-api can't start on revision 4"],
      ["Needs attention", "checkout-api-4-1"],
      ["Needs attention", "checkout-api-4-0"],
      ["Recent", "auth-api"],
    ]);
    expect(fake.requests("list_query")).toEqual([]);
  } finally {
    vi.useRealTimers();
  }
});

test("with the field empty and discovery that comes at 2.9 s, the answer still follows after 3 s, with the totals that came and the other lists by their word alone", async () => {
  const fake = scripted();
  fake.reply("resources_watch", () => null);
  fake.reply("attention_query", () =>
    attention({ total: 1, causes: [CRASHING] }),
  );
  fake.reply("list_query", ({ query }) =>
    query.gvr.resource === "pods"
      ? listed([], { total: TOTALS.pods ?? 0 })
      : new Promise<ListedRows>(() => undefined),
  );
  const { workbench } = await kube(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    recent: [{ uri: DEPLOYMENT, title: "auth-api" }],
  }));
  const resolved = workbench.quickAccess.resolve("");
  if (!resolved) throw new Error("no provider");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    let items: readonly QuickPickItem[] | undefined;
    void Promise.resolve(resolved.provider.items("", opening())).then(
      (answer) => {
        items = answer;
      },
    );
    await vi.advanceTimersByTimeAsync(2_900);
    act(() => {
      fake.stream("resources_watch").push({
        state: "ready",
        cluster: "https://prod-eu.example:6443",
        resources: [...DISCOVERY],
      });
    });
    await vi.advanceTimersByTimeAsync(50);
    expect(fake.requests("list_query")).toHaveLength(4);
    expect(items).toBeUndefined();
    await vi.advanceTimersByTimeAsync(50);
    expect(
      items?.map((item) => [item.group, item.label, item.description]),
    ).toEqual([
      ["Needs attention", "checkout-api can't start on revision 4", "payments"],
      ["Needs attention", "checkout-api-4-1", "payments"],
      ["Needs attention", "checkout-api-4-0", "payments"],
      ["Recent", "auth-api", "auth"],
      ["Lists", "Nodes", ":no"],
      ["Lists", "Pods", "5,000 · :po"],
      ["Lists", "Deployments", ":deploy"],
      ["Lists", "Events", ":ev"],
    ]);
  } finally {
    vi.useRealTimers();
  }
});

const SHORT_ROW = "web is short of ready";

const LEFT_OUT: [string, Partial<Attention>, string[], string | undefined][] = [
  [
    "pods that were refused",
    {
      joined: {
        state: "refused",
        error: wire("server.forbidden", "You may not list pods."),
      },
    },
    [SHORT_ROW, "Failing pods are not listed: You may not list pods."],
    "server.forbidden",
  ],
  [
    "pods past the scope's share",
    { joined: { state: "pastShare" } },
    [
      SHORT_ROW,
      "Failing pods are not listed: the scope reads more namespaces than its share of the cluster's watches.",
    ],
    undefined,
  ],
  [
    "Deployments that were refused",
    { status: { state: "forbidden", verb: "list", resource: "deployments" } },
    [SHORT_ROW, "You may not list deployments."],
    "server.forbidden",
  ],
  [
    "pods and Deployments that were both refused",
    {
      joined: {
        state: "refused",
        error: wire("server.forbidden", "You may not list pods."),
      },
      status: { state: "forbidden", verb: "list", resource: "deployments" },
    },
    [
      SHORT_ROW,
      "Failing pods are not listed: You may not list pods.",
      "You may not list deployments.",
    ],
    "server.forbidden",
  ],
  [
    "the credentials refused for every read",
    {
      joined: {
        state: "refused",
        error: wire(
          "server.unauthorized",
          "The cluster does not accept the credentials.",
        ),
      },
      status: { state: "unauthorized" },
    },
    [SHORT_ROW, "The cluster does not accept the credentials."],
    "server.unauthorized",
  ],
  [
    "the credential plugin failed for every read",
    {
      joined: {
        state: "refused",
        error: wire(
          "credentials.plugin-failed",
          "The credential plugin failed.",
        ),
      },
      status: {
        state: "error",
        error: wire(
          "credentials.plugin-failed",
          "The credential plugin failed.",
        ),
      },
    },
    [SHORT_ROW, "The credential plugin failed."],
    "credentials.plugin-failed",
  ],
  [
    "a read that has not listed",
    { status: { state: "connecting" }, total: 0, causes: [] },
    ["Not listed yet."],
    undefined,
  ],
  [
    "a read that is still listing",
    { status: { state: "syncing", loaded: 40 } },
    [SHORT_ROW, "Still listing, more may follow."],
    undefined,
  ],
  [
    "pods refused in some namespaces and a read that is still listing",
    {
      joined: {
        state: "refusedIn",
        namespaces: ["ledger"],
        error: wire("server.forbidden", "You may not list pods."),
      },
      status: { state: "syncing", loaded: 40 },
    },
    [
      SHORT_ROW,
      "Failing pods of ledger are not listed: You may not list pods.",
      "Still listing, more may follow.",
    ],
    undefined,
  ],
  [
    "pods that were refused and a read that has not listed",
    {
      joined: {
        state: "refused",
        error: wire("server.forbidden", "You may not list pods."),
      },
      status: { state: "connecting" },
      total: 0,
      causes: [],
    },
    ["Failing pods are not listed: You may not list pods.", "Not listed yet."],
    undefined,
  ],
];

test.each(LEFT_OUT)(
  "with the field empty and %s a row under the causes says why and cannot be chosen",
  async (_, rest, labels, code) => {
    const { fake, run } = await kube();
    fake.reply("attention_query", () =>
      attention({ total: 1, causes: [SHORT], ...rest }),
    );
    counting(fake);
    const { items } = await run("");
    const group = items.filter((item) => item.group === "Needs attention");
    expect(group.map((item) => item.label)).toEqual(labels);
    expect(group[group.length - 1]).toMatchObject({
      disabled: true,
      ...(code && { code }),
    });
  },
);

test("with the field empty a read that listed everything adds no row to the causes", async () => {
  const { fake, run } = await kube();
  fake.reply("attention_query", () => attention({ total: 1, causes: [SHORT] }));
  counting(fake);
  const { items } = await run("");
  expect(
    items
      .filter((item) => item.group === "Needs attention")
      .map((item) => item.label),
  ).toEqual([SHORT_ROW]);
});

test("the no-prefix provider says how to search, which the widget shows while the field is empty", async () => {
  const { workbench } = await kube();
  expect(workbench.quickAccess.resolve("")?.provider.tip).toBe(
    "Type to find a pod by name; /regex/ and !name work too.",
  );
});

test("no prefix shows the recent editors that match, best first, and opens one", async () => {
  const { workbench, run } = await withRecent();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const found = await run("auth-api");
  const recent = found.items.filter((item) => item.group === "Recent");
  expect(recent.map((item) => [item.label, item.matches])).toEqual([
    ["auth-api", [{ start: 0, end: 8 }]],
    ["auth-api-config", [{ start: 0, end: 8 }]],
  ]);
  await found.accept(0);
  expect(open).toHaveBeenLastCalledWith(DEPLOYMENT, { side: false });
  await found.accept(1, true);
  expect(open).toHaveBeenLastCalledWith(CONFIG, { side: true });
  const pod = found.items.findIndex((item) => item.group === "Pods");
  await found.accept(pod, true);
  expect(open).toHaveBeenLastCalledWith(
    `twigo://prod-eu/list/v1/pods?q=${found.items[pod]?.label ?? ""}`,
    { preview: true, side: true },
  );
});

test("no prefix keeps the recent editors that match when the pods' query is refused, and says why among the pods", async () => {
  const { fake, workbench, run } = await withRecent();
  const uri = "twigo://prod-eu/forwards";
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    recent: [...state.recent, { uri, title: "Forwards /(/" }],
  }));
  fake.refuse("list_query", "filter.invalid-regex");
  const { items } = await run("/(/");
  expect(items).toMatchObject([
    { id: `recent:${uri}`, label: "Forwards /(/", group: "Recent" },
    { group: "Pods", disabled: true, code: "filter.invalid-regex" },
  ]);
});

test("a space's connection carries its Kubernetes version once connected", async () => {
  const { workbench } = await kube();
  await vi.waitFor(() => {
    expect(workbench.spaceStatus.get("prod-eu")).toEqual({
      tone: "ok",
      label: "Connected",
      version: "v1.33.4",
    });
  });
  expect(workbench.spaceStatus.get("staging")).toEqual({
    tone: "idle",
    label: "Not connected yet",
  });
});

test("no prefix asks Rust for the first pods of the space's namespaces by the text typed", async () => {
  const { fake, workbench, run } = await kube();
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["auth", "ledger"],
  }));
  const found = await run("  auth-api ");
  expect(fake.requests("list_query")).toEqual([
    {
      query: listQuery({
        space: "prod-eu",
        gvr: PODS,
        namespaced: true,
        namespaces: ["auth", "ledger"],
        text: "auth-api",
        nameOnly: true,
        sort: { column: "Name", descending: false },
      }),
      rows: 30,
    },
  ]);
  expect(found.items.length).toBeGreaterThan(0);
});

test("no prefix offers the pods of the namespaces that have listed while another is still queued", async () => {
  const { fake, workbench, run } = await kube();
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["auth", "default", "ledger", "payments", "search"],
  }));
  fake.reply("list_query", () =>
    listed([...AUTH_PODS, LEDGER_POD], {
      status: { state: "stale" },
      parts: {
        count: 5,
        omitted: 0,
        unready: [
          {
            part: { kind: "namespace", name: "search" },
            state: { state: "queued" },
            shown: false,
          },
        ],
      },
    }),
  );
  expect((await run("api")).items.map(({ id }) => id)).toEqual(
    [...AUTH_PODS, LEDGER_POD].map(({ id }) => id),
  );
});
