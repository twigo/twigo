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
import type {
  Column,
  Item,
  ListQuery,
  Row,
  RowGroup,
  Run,
} from "@twigo/protocol";
import { withScreenSize } from "@twigo/ui/testing";
import { answering, METERED_POD_COLUMNS, serving } from "../../test/cluster";
import { installing, mountKube, openList, spoken, used } from "../../test/fake";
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
  groupBy: ListQuery["groupBy"],
  groups: readonly RowGroup[] = GROUPS,
) {
  const items: Item[] = [];
  const runs: Run[] = [];
  const upserts: Row[] = [];
  for (const { id, workload } of groups) {
    const open = groupBy?.closed === groupBy?.toggled.includes(id);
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
  answering(fake, (query) => sequence(query.groupBy, groups));
  fake.reply("list_set_view", ({ id, groupBy }) => {
    const list = fake.streams("list_subscribe").find((each) => each.id === id);
    queueMicrotask(() => {
      list?.push(sequence(groupBy, groups));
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
  expect(textOf(gateway, "Pods")).toBe("0/3");
  expect(gateway.getAttribute("data-tone")).toBe("error");
  expect(textOf(gateway, "CPU")).toBe("25m");
  expect(
    within(named("kube-apiserver")).getByRole("img", { name: "Pod" }),
  ).toBeDefined();
  expect(textOf(named("kube-apiserver"), "Pods")).toBe("2/2");
  expect(within(named("kube-apiserver")).getByText("2/2").className).toContain(
    "text-support",
  );

  await click(within(gateway).getByRole("button", { name: "Expand" }));
  const child = named("7cc94bdd97-2dffx");
  expect(child.getAttribute("aria-level")).toBe("2");
  expect(textOf(child, "Namespace")).toBe("");
  expect(textOf(child, "Pods")).toBe("CrashLoopBackOff");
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

test("a pod's tab opens on its Overview where the details show a view that only its workload has", async () => {
  const workbench = await openList(grouped());
  await click(named("payment-gateway"));
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  fireEvent.click(screen.getByRole("tab", { name: "History" }));
  await settle();
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  await click(named("7cc94bdd97-2dffx"));
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  void workbench.commands.execute(
    "k8s.resource.openEditor",
    workbench.keys.lookup(grid()),
  );
  await settle();
  expect(
    within(screen.getByRole("region", { name: /^Pod / })).getByRole("tab", {
      selected: true,
    }).textContent,
  ).toBe("Overview");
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

const REPLICA_SET = "ReplicaSet.apps/payments/payment-gateway-7cc94bdd97";
const under = (workload: string, pod: Row): Row => ({
  ...pod,
  cells: pod.cells.map((cell) => (cell === GATEWAY ? workload : cell)),
});

const [CRASHED] = PODS[GATEWAY] ?? [];
if (!CRASHED) throw new Error("no pod");

async function goTo(fake: FakeBackend, found: Row) {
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
}

const toggledIn = (fake: FakeBackend) =>
  fake.requests("list_set_view").slice(-1)[0]?.groupBy;

test("a pod gone to stays in sight as its ReplicaSet turns out to be of a Rollout", async () => {
  const rollout = "Rollout.argoproj.io/payments/payment-gateway";
  let over = REPLICA_SET;
  const fake = serving(createFake());
  const say = (groupBy: ListQuery["groupBy"]) => {
    const [group] = GROUPS;
    if (!group?.workload) throw new Error("no workload");
    const { object, row: of } = group.workload;
    const batch = sequence(groupBy, [
      { ...group, id: over, workload: { object, row: { ...of, id: over } } },
    ]);
    const open = groupBy?.closed === groupBy?.toggled.includes(over);
    const pods = open ? (PODS[GATEWAY] ?? []) : [];
    fake.stream("list_subscribe").push({
      ...batch,
      window: {
        start: 0,
        items: [{ group: over, open }, ...pods.map(({ id }) => id)],
      },
      upserts: pods.map((each) => under(over, each)),
      runs: [
        { of: "group", lined: true, count: 1 },
        ...(open
          ? [{ of: "row" as const, lined: false, count: pods.length }]
          : []),
      ],
    });
  };
  fake.reply("list_subscribe", ({ groupBy }) => {
    queueMicrotask(() => {
      say(groupBy);
    });
    return 1;
  });
  fake.reply("list_set_view", ({ groupBy }) => {
    queueMicrotask(() => {
      say(groupBy);
    });
    return null;
  });
  fake.reply("list_set_window", () => null);
  await goTo(fake, under(REPLICA_SET, CRASHED));
  expect(named("7cc94bdd97-2dffx").getAttribute("aria-selected")).toBe("true");
  over = rollout;
  act(() => {
    say(fake.stream("list_subscribe").request.groupBy);
  });
  await settle();
  expect(named("7cc94bdd97-2dffx").getAttribute("aria-selected")).toBe("true");
  expect(toggledIn(fake)?.toggled).toContain(rollout);
});

test("closing a workload while the pod gone to has not come closes and selects it, and leaves the others open", async () => {
  const fake = grouped();
  await goTo(
    fake,
    pod(GATEWAY, "payments", "payment-gateway-gone", "Running", null),
  );
  expect(rows()).toHaveLength(7);
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Collapse" }),
  );
  expect(toggledIn(fake)).toEqual({
    column: "Workload",
    closed: true,
    toggled: [APISERVER],
  });
  expect(
    screen.getByRole("complementary", { name: "Deployment details" }),
  ).toBeDefined();
});

test.each([
  ["", GATEWAY],
  [", which only a list that reads the pod's ReplicaSet can name", REPLICA_SET],
])("going to a pod opens the workload over it%s", async (_, said) => {
  await goTo(grouped(), under(said, CRASHED));
  expect(named("7cc94bdd97-2dffx").getAttribute("aria-selected")).toBe("true");
  expect(rows()).toHaveLength(5);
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

test("over marked pods the bar offers what acts on pods, whatever row is selected", async () => {
  const many = (title: string) => ({
    name: title.toLowerCase(),
    title,
    icon: null,
    pinned: false,
    many: true,
    asks: false,
    writes: { what: "object" as const },
  });
  const kinds = [
    { ...spoken("apps", "Deployment", "deployments"), actions: [many("Sync")] },
    { ...spoken("", "Pod", "pods"), actions: [many("Poke")] },
  ];
  const fake = installing([used("widgets", kinds)], grouped());
  fake.reply("extension_preview", null);
  await openList(fake);
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  for (const name of ["7cc94bdd97-2dffx", "7cc94bdd97-9x9t9"])
    await click(within(named(name)).getByRole("checkbox"));
  const offered = () => {
    const bar = screen
      .getAllByRole("toolbar")
      .find(({ textContent }) => textContent.includes("2 marked"));
    return ["Sync…", "Poke…"].filter((name) =>
      within(bar ?? document.body).queryByRole("button", { name }),
    );
  };
  for (const row of ["7cc94bdd97-2dffx", "payment-gateway"]) {
    await click(named(row));
    await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
    expect(offered()).toEqual(["Poke…"]);
  }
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
  answering(
    fake,
    listBatch({
      total: 1,
      columns: [...columns],
      window: { start: 0, items: [agent.id] },
      upserts: [agent],
      runs: [{ of: "row", lined: false, count: 1 }],
    }),
  );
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
  expect(textOf(only, "Pods")).toBe("2/3");
  expect(only?.style.height).toBe("24px");
  expect(only?.querySelectorAll("[data-fill]")).toHaveLength(3);
  expect(within(list).queryByRole("img")).toBeNull();

  screenSize.resize(list, 330);
  await settle(2);
  const [narrow] = within(list).getAllByRole("row").slice(1);
  expect(textOf(narrow, "Pods")).toBe("2/3");
  expect(narrow?.querySelectorAll("[data-fill]")).toHaveLength(0);
});

const DELETE = { code: "Backspace", key: "Backspace", metaKey: true };
const press = async (init: KeyboardEventInit) => {
  act(() => {
    grid().focus();
    fireEvent.keyDown(grid(), init);
  });
  await settle(2);
};
const cursorName = () => {
  const at = rows().find((each) => each.hasAttribute("data-cursor"));
  return at && textOf(at, "Name").trim();
};
const cancelled = (workbench: Awaited<ReturnType<typeof openList>>) =>
  vi
    .spyOn(workbench.operations, "run")
    .mockResolvedValue({ state: "cancelled" });

test("closing the workload over the selected pod selects the workload, so the keys act on the row that shows as chosen", async () => {
  const run = cancelled(await openList(grouped()));
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  await click(named("7cc94bdd97-2dffx"));
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Collapse" }),
  );
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  expect(cursorName()).toBe("payment-gateway");
  expect(
    screen.getByRole("complementary", { name: "Deployment details" }),
  ).toBeDefined();
  await press(DELETE);
  expect(run.mock.calls[0]?.[0]).toMatchObject({
    targets: [{ gvr: { resource: "deployments" }, name: "payment-gateway" }],
  });
});

test("closing the workload over the selected pod selects the workload though the pod is out of the loaded rows", async () => {
  const fake = grouped();
  await openList(fake);
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  const last = rows()[3];
  if (!last) throw new Error("no pod");
  await click(last);
  act(() => {
    fake.stream("list_subscribe").push(
      listBatch({
        total: 5,
        window: {
          start: 0,
          items: [{ group: GATEWAY, open: true }, CRASHED.id],
        },
        upserts: [CRASHED],
        groups: [...GROUPS],
      }),
    );
  });
  await settle();
  expect(cursorName()).toBeUndefined();
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Collapse" }),
  );
  expect(cursorName()).toBe("payment-gateway");
});

test("the arrows pass over a row that opens no object, and Right opens it", async () => {
  const fake = grouped([...GROUPS, OF_NODE]);
  await openList(fake);
  await click(named("payment-gateway"));
  await press({ code: "ArrowDown", key: "ArrowDown" });
  expect(cursorName()).toBe("kube-apiserver");
  await press({ code: "ArrowDown", key: "ArrowDown" });
  expect(cursorName()).toBe("cp1");
  await press({ code: "ArrowUp", key: "ArrowUp" });
  await press({ code: "ArrowRight", key: "ArrowRight" });
  expect(fake.requests("list_set_view").slice(-1)[0]?.groupBy?.toggled).toEqual(
    [APISERVER],
  );
});

test("a row that opens no object has no menu, and a double-click opens it once", async () => {
  await openList(grouped());
  const menuOf = (name: string) => {
    fireEvent.pointerEnter(named(name));
    return within(named(name)).queryByRole("button", { name: "Row actions" });
  };
  expect(menuOf("payment-gateway")).not.toBeNull();
  expect(menuOf("kube-apiserver")).toBeNull();
  act(() => {
    fireEvent.contextMenu(named("kube-apiserver"));
  });
  expect(screen.queryByRole("menu")).toBeNull();
  for (const detail of [1, 2]) {
    fireEvent.mouseDown(named("kube-apiserver"), { detail });
    fireEvent.click(named("kube-apiserver"), { detail });
  }
  await settle();
  expect(named("kube-apiserver").getAttribute("aria-expanded")).toBe("true");
});

const apiserverOf = (node: string | undefined) =>
  workload(
    APISERVER,
    ["kube-system", "kube-apiserver"],
    "healthy",
    node === undefined
      ? null
      : {
          group: "",
          version: "v1",
          kind: "Pod",
          namespace: "kube-system",
          name: `kube-apiserver-${node}`,
        },
  );

test.each(["cp2", undefined])(
  "a selected row of static pods acts on the pod of the node it was chosen for no longer, once it stands for %s",
  async (node) => {
    const fake = grouped([apiserverOf("cp1")]);
    const run = cancelled(await openList(fake));
    await click(named("kube-apiserver"));
    act(() => {
      fake
        .stream("list_subscribe")
        .push(listBatch({ total: 1, groups: [apiserverOf(node)] }));
    });
    await settle();
    await press(DELETE);
    expect(run).not.toHaveBeenCalled();
  },
);

test("Escape clears the marks at once where no details show, as on a row that opens no object", async () => {
  await openList(grouped());
  await click(
    within(named("payment-gateway")).getByRole("button", { name: "Expand" }),
  );
  await click(
    within(named("7cc94bdd97-2dffx")).getByRole("checkbox", {
      name: "Mark row",
    }),
  );
  await click(named("payment-gateway"));
  await click(named("kube-apiserver"));
  expect(screen.queryByRole("complementary")).toBeNull();
  await press({ code: "Escape", key: "Escape" });
  expect(screen.queryByRole("checkbox", { name: "Unmark row" })).toBeNull();
});

async function group(name: string) {
  act(() => {
    fireEvent.pointerDown(screen.getByRole("button", { name: /^Group rows/ }), {
      button: 0,
      pointerType: "mouse",
    });
  });
  act(() => {
    fireEvent.click(screen.getByRole("menuitem", { name }));
  });
  await settle(2);
}

async function sortBy(name: RegExp) {
  await click(
    within(screen.getByRole("columnheader", { name })).getByRole("button"),
  );
}

test("Pods sorts by Ready, and a sort by the Status it stands for waits for the flat list", async () => {
  const fake = grouped();
  await openList(fake);
  const sorted = () => fake.requests("list_set_view").slice(-1)[0]?.sort;
  const marks = () =>
    screen
      .getAllByRole("columnheader")
      .filter((header) => header.getAttribute("aria-sort")?.endsWith("ending"))
      .map(({ textContent }) => textContent);
  await sortBy(/^Pods/);
  expect(sorted()).toEqual({ column: "Ready", descending: false });
  expect(marks()).toEqual(["Pods"]);
  await group("None");
  expect(marks()).toEqual(["Ready"]);
  await sortBy(/^Status/);
  expect(sorted()).toEqual({ column: "Status", descending: false });
  await group("Workload");
  expect(sorted()).toBeNull();
  expect(marks()).toEqual([]);
  await group("None");
  expect(sorted()).toEqual({ column: "Status", descending: false });
});

test("a pod that runs and is not ready says so under its workload, where its ready sibling says only that it runs", async () => {
  const of = (suffix: string, ready: string, health: string): Row => {
    const base = pod(
      GATEWAY,
      "payments",
      `payment-gateway-7cc94bdd97-${suffix}`,
      "Running",
      16,
    );
    return {
      ...base,
      cells: base.cells.map((cell, at) =>
        COLUMNS[at]?.name === "Ready"
          ? ready
          : COLUMNS[at]?.name === "Health"
            ? health
            : cell,
      ),
    };
  };
  const pods = [of("aaaaa", "0/1", "pending"), of("bbbbb", "1/1", "healthy")];
  const fake = serving(createFake());
  answering(
    fake,
    listBatch({
      total: 2,
      columns: [...COLUMNS],
      window: {
        start: 0,
        items: [{ group: GATEWAY, open: true }, ...pods.map(({ id }) => id)],
      },
      upserts: pods,
      groups: [...GROUPS],
      runs: [
        { of: "group", lined: true, count: 1 },
        { of: "row", lined: false, count: 2 },
      ],
    }),
  );
  fake.reply("list_set_window", () => null);
  await openList(fake);
  expect(textOf(named("7cc94bdd97-aaaaa"), "Pods")).toBe("0/1 Running");
  expect(textOf(named("7cc94bdd97-bbbbb"), "Pods")).toBe("Running");
});
