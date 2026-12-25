import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createFake,
  listBatch,
  podRow,
  row,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Column, Item, Row, RowGroup, Run } from "@twigo/protocol";
import { withScreenSize } from "@twigo/ui/testing";
import { METERED_POD_COLUMNS, serving } from "../../test/cluster";
import { mountKube, openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { DWELL_MS } from "../Details";

const screenSize = withScreenSize(1600);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const COLUMNS: readonly Column[] = [
  ...METERED_POD_COLUMNS,
  { name: "Workload", kind: "workload", priority: 1 },
];
const AGE = METERED_POD_COLUMNS.findIndex(({ kind }) => kind === "age");

const GATEWAY = "Deployment.apps/payments/payment-gateway";
const APISERVER = "Pod./kube-system/kube-apiserver";

function pod(
  group: string,
  namespace: string,
  name: string,
  status: string,
  generated: number | null,
): Row {
  const base = podRow(name, {
    namespace,
    status,
    ready: status === "Running" ? "1/1" : "0/1",
  });
  return {
    ...base,
    cells: [
      ...base.cells.slice(0, AGE - 2),
      null,
      null,
      ...base.cells.slice(AGE - 2),
      group,
    ],
    generated,
  };
}

const PODS: Readonly<Record<string, readonly Row[]>> = {
  [GATEWAY]: ["2dffx", "9x9t9", "hlxlk"].map((suffix) =>
    pod(
      GATEWAY,
      "payments",
      `payment-gateway-7cc94bdd97-${suffix}`,
      "CrashLoopBackOff",
      16,
    ),
  ),
  [APISERVER]: ["cp1", "cp2"].map((node) =>
    pod(APISERVER, "kube-system", `kube-apiserver-${node}`, "Running", null),
  ),
};

function workload(
  id: string,
  [namespace, name]: readonly [string, string],
  health: "failing" | "healthy",
  object: NonNullable<RowGroup["workload"]>["object"],
): RowGroup {
  const pods = PODS[id]?.length ?? 0;
  const healthy = health === "healthy" ? pods : 0;
  return {
    id,
    rows: pods,
    counts: [{ value: health, count: pods }],
    workload: {
      row: row(
        id,
        [
          name,
          namespace,
          `${String(healthy)}/${String(pods)}`,
          health === "healthy" ? "Running" : "CrashLoopBackOff",
          "0",
          25_000_000,
          64 * 1024 * 1024,
          null,
          "",
          "",
          "",
          "",
          health,
          id,
        ],
        {
          pods: { failing: pods - healthy, pending: 0, healthy, finished: 0 },
          why:
            health === "failing"
              ? { status: "CrashLoopBackOff", said: "FATAL config" }
              : null,
        },
      ),
      object,
    },
  };
}

const GROUPS: readonly RowGroup[] = [
  workload(GATEWAY, ["payments", "payment-gateway"], "failing", {
    group: "apps",
    version: "v1",
    kind: "Deployment",
    namespace: "payments",
    name: "payment-gateway",
  }),
  workload(APISERVER, ["kube-system", "kube-apiserver"], "healthy", null),
];
const OF_NODE = workload("Node./cp1", ["", "cp1"], "healthy", {
  group: "",
  version: "v1",
  kind: "Node",
  namespace: null,
  name: "cp1",
});

function sequence(
  toggled: readonly string[],
  groups: readonly RowGroup[] = GROUPS,
) {
  const items: Item[] = [];
  const runs: Run[] = [];
  const upserts: Row[] = [];
  for (const { id, workload } of groups) {
    const open = toggled.includes(id);
    items.push({ group: id, open });
    runs.push({
      of: "group",
      lined: Boolean(workload?.row.why),
      count: 1,
    });
    if (!open) continue;
    const pods = PODS[id] ?? [];
    items.push(...pods.map((each) => each.id));
    upserts.push(...pods);
    runs.push({ of: "row", lined: false, count: pods.length });
  }
  return listBatch({
    total: 5,
    columns: [...COLUMNS],
    window: { start: 0, items },
    upserts,
    groups: [...groups],
    runs,
    counts: [
      { value: "failing", count: 3 },
      { value: "healthy", count: 2 },
    ],
  });
}

function grouped(groups: readonly RowGroup[] = GROUPS): FakeBackend {
  const fake = serving(createFake());
  fake.reply("list_subscribe", (query, stream) => {
    queueMicrotask(() => {
      stream.push(sequence(query.groupBy?.toggled ?? [], groups));
    });
    return fake.streams("list_subscribe").length;
  });
  fake.reply("list_set_view", ({ id, groupBy }) => {
    const list = fake.streams("list_subscribe").find((each) => each.id === id);
    queueMicrotask(() => {
      list?.push(sequence(groupBy?.toggled ?? [], groups));
    });
    return null;
  });
  fake.reply("list_set_window", () => null);
  return fake;
}

const grid = () => screen.getByRole("treegrid", { name: "Pods" });
const rows = () => within(grid()).getAllByRole("row").slice(1);
const textOf = (each: HTMLElement | undefined, column: string) =>
  each?.querySelector(`[data-column="${column}"]`)?.textContent ?? "";
const named = (name: string) => {
  const found = rows().find((each) => textOf(each, "Name").trim() === name);
  if (!found) throw new Error(`no row ${name}`);
  return found;
};
const click = async (each: HTMLElement) => {
  act(() => {
    fireEvent.click(each);
  });
  await settle();
};

test("pods group by workload, a workload over its pods, whose names tell them apart", async () => {
  const fake = grouped();
  await openList(fake);
  expect(fake.stream("list_subscribe").request.annotated).toBe(true);
  expect(fake.stream("list_subscribe").request.groupBy).toEqual({
    column: "Workload",
    closed: true,
    toggled: [],
  });
  expect(
    screen
      .getAllByRole("columnheader")
      .map((header) => header.textContent)
      .filter(Boolean),
  ).toEqual(["Name", "Namespace", "Pods", "Restarts", "CPU", "Memory", "Age"]);
  const gateway = named("payment-gateway");
  expect(
    within(gateway).getByRole("img", { name: "Deployment" }),
  ).toBeDefined();
  expect(textOf(gateway, "Status")).toBe("0/3");
  expect(gateway.getAttribute("data-tone")).toBe("error");
  expect(textOf(gateway, "CPU")).toBe("25m");
  expect(
    within(named("kube-apiserver")).getByRole("img", { name: "Pod" }),
  ).toBeDefined();
  expect(textOf(named("kube-apiserver"), "Status")).toBe("2/2");
  expect(within(named("kube-apiserver")).getByText("2/2").className).toContain(
    "text-support",
  );

  await click(within(gateway).getByRole("button", { name: "Expand" }));
  const child = named("7cc94bdd97-2dffx");
  expect(child.getAttribute("aria-level")).toBe("2");
  expect(textOf(child, "Namespace")).toBe("");
  expect(textOf(child, "Status")).toBe("CrashLoopBackOff");
  expect(child.hasAttribute("data-tone")).toBe(false);
});

test("a troubled workload says why on a second line, whole in a tooltip only where it is cut", async () => {
  await openList(grouped());
  const said = () =>
    within(named("payment-gateway")).getByText("FATAL config").parentElement;
  expect(said()?.textContent).toBe("CrashLoopBackOff FATAL config");
  const line = said();
  if (!line) throw new Error("no line");
  fireEvent.pointerEnter(line);
  expect(line.getAttribute("title")).toBeNull();
  Object.defineProperty(line, "scrollWidth", { value: line.clientWidth + 1 });
  fireEvent.pointerEnter(line);
  expect(line.getAttribute("title")).toBe("CrashLoopBackOff FATAL config");
});

test("a workload's row stands for its object: its details, its access answers and its menu go by the object's kind", async () => {
  const fake = grouped();
  await openList(fake);
  await click(named("payment-gateway"));
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  expect(
    screen.getByRole("complementary", { name: "Deployment details" }),
  ).toBeDefined();
  expect(
    fake.streams("object_open").slice(-1)[0]?.request.object,
  ).toMatchObject({
    gvr: { group: "apps", resource: "deployments" },
    namespace: "payments",
    name: "payment-gateway",
  });
  expect(
    fake
      .requests("access_review")
      .flatMap(({ checks }) => checks)
      .filter((check) => check.name === "payment-gateway")
      .map((check) => check.resource),
  ).not.toContain("pods");
  act(() => {
    fireEvent.contextMenu(named("payment-gateway"));
  });
  const items = screen
    .getAllByRole("menuitem")
    .map((item) => item.textContent)
    .join("\n");
  expect(items).toContain("Restart");
  expect(items).toContain("Scale");
  expect(items).not.toContain("Cordon");
});

test("a row that opens no object, static pods of several nodes, opens on a click and selects nothing", async () => {
  const fake = grouped();
  await openList(fake);
  await click(named("payment-gateway"));
  await click(named("kube-apiserver"));
  expect(screen.queryByRole("complementary")).toBeNull();
  expect(fake.requests("list_set_view").slice(-1)[0]?.groupBy?.toggled).toEqual(
    [APISERVER],
  );
  expect(named("kube-apiserver-cp1").getAttribute("aria-level")).toBe("2");
});

test("no grouping is offered beside Workload, and a person who takes it gets the flat list", async () => {
  const fake = grouped();
  await openList(fake);
  act(() => {
    fireEvent.pointerDown(screen.getByRole("button", { name: /^Group rows/ }), {
      button: 0,
      pointerType: "mouse",
    });
  });
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toEqual(["Workload", "None", "Namespace", "Status", "Node"]);
  act(() => {
    fireEvent.click(screen.getByRole("menuitem", { name: "None" }));
  });
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]?.groupBy).toBeNull();
});

test("going to a pod opens the workload over it", async () => {
  const fake = grouped();
  const found = PODS[GATEWAY]?.[0];
  if (!found) throw new Error("no pod");
  fake.reply("list_query", () => ({
    total: 1,
    columns: [...COLUMNS],
    rows: [found],
    counts: null,
    status: { state: "ready" },
    parts: { count: 1, unready: [], omitted: 0 },
  }));
  const workbench = await mountKube(fake);
  const resolved = workbench.quickAccess.resolve("2dffx");
  if (!resolved) throw new Error("no provider");
  const items = await resolved.provider.items(resolved.filter, {
    lookup: () => undefined,
  });
  const item = items.find(({ label }) => label.startsWith("payment-gateway"));
  if (!item) throw new Error("no pod found");
  await act(async () => {
    await resolved.provider.accept(
      item,
      resolved.filter,
      { lookup: () => undefined },
      { side: false },
    );
  });
  await settle();
  expect(named("7cc94bdd97-2dffx").getAttribute("aria-selected")).toBe("true");
  expect(
    screen.getByRole("complementary", { name: "Pod details" }),
  ).toBeDefined();
});

test("marked pods are deleted in their namespaces, whatever the selected workload's object is", async () => {
  const fake = grouped([...GROUPS, OF_NODE]);
  const workbench = await openList(fake);
  const run = vi
    .spyOn(workbench.operations, "run")
    .mockResolvedValue({ state: "cancelled" });
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  await click(
    within(named("7cc94bdd97-2dffx")).getByRole("checkbox", {
      name: "Mark row",
    }),
  );
  await click(named("cp1"));
  fireEvent.keyDown(grid(), {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(run.mock.calls[0]?.[0]).toMatchObject({
    action: "delete",
    targets: [{ namespaced: true, namespace: "payments" }],
  });
});

test("a kind that wants pods draws its Ready as Pods over the ratio it wants, without the columns that repeat it, which its filter does not read", async () => {
  const columns: readonly Column[] = [
    { name: "Name", kind: "string", priority: 0 },
    { name: "Namespace", kind: "string", priority: 0 },
    { name: "Desired", kind: "integer", priority: 0 },
    { name: "Current", kind: "integer", priority: 0 },
    { name: "Ready", kind: "integer", priority: 0 },
    { name: "Age", kind: "age", priority: 0 },
    { name: "Health", kind: "health", priority: 1 },
  ];
  const agent = row(
    "prod-eu/kube-system/agent",
    ["agent", "kube-system", 3, 3, 2, null, "pending"],
    { pods: { failing: 0, pending: 1, healthy: 2, finished: 0 } },
  );
  const fake = serving(createFake());
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(
        listBatch({
          total: 1,
          columns: [...columns],
          window: { start: 0, items: [agent.id] },
          upserts: [agent],
          runs: [{ of: "row", lined: false, count: 1 }],
        }),
      );
    });
    return fake.streams("list_subscribe").length;
  });
  await openList(fake, "twigo://prod-eu/list/apps/v1/daemonsets?q=agent");
  expect(fake.stream("list_subscribe").request.columns).toEqual({
    Desired: false,
    Current: false,
    "Up-to-date": false,
    Available: false,
  });
  const list = screen.getByRole("grid");
  expect(
    within(list)
      .getAllByRole("columnheader")
      .map((header) => header.textContent)
      .filter(Boolean),
  ).toEqual(["Name", "Namespace", "Pods", "Age"]);
  const [only] = within(list).getAllByRole("row").slice(1);
  expect(textOf(only, "Ready")).toBe("2/3");
  expect(only?.style.height).toBe("28px");
  expect(only?.querySelectorAll("[data-fill]")).toHaveLength(3);
  expect(within(list).queryByRole("img")).toBeNull();

  screenSize.resize(list, 330);
  await settle(2);
  const [narrow] = within(list).getAllByRole("row").slice(1);
  expect(textOf(narrow, "Ready")).toBe("2/3");
  expect(narrow?.querySelectorAll("[data-fill]")).toHaveLength(0);
});
