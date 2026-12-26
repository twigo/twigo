import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  Attention,
  Cause,
  Change,
  Discovered,
  RowHealth,
  ValueCount,
} from "@twigo/protocol";
import {
  attentionBatch,
  cause,
  context,
  createFake,
  extensions,
  listBatch,
  REPORT,
  RESOURCES,
  space,
  wire,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { carriesCode, tabOf, tabsIn } from "@twigo/workbench/testing";
import { POD_STATUSES, POD_TOTAL } from "../../test/cluster";
import { mountKube, spoken, used } from "../../test/fake";
import { settle } from "../../test/workbench";
import { useFits } from "../object/pageStage";
import { podsUnread } from "./attention";

vi.mock("../object/pageStage", async (original) => {
  const actual = await original<typeof import("../object/pageStage")>();
  return { ...actual, useFits: vi.fn(actual.useFits) };
});

vi.mock("./attention", async (original) => {
  const actual = await original<typeof import("./attention")>();
  return { ...actual, podsUnread: vi.fn(actual.podsUnread) };
});

const layout = withScreenSize();

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const counted = (total: number, counts: readonly ValueCount[]) =>
  listBatch({ total, counts: [...counts] });

function podsTally(
  total: number,
  healths: Partial<Record<RowHealth, Readonly<Record<string, number>>>>,
) {
  const groups = Object.entries(healths).map(([id, statuses]) => {
    const counts = Object.entries(statuses).map(([value, count]) => ({
      value,
      count,
    }));
    const rows = counts.reduce((sum, { count }) => sum + count, 0);
    return { id, rows, counts, workload: null };
  });
  return listBatch({
    total,
    counts: groups.flatMap(({ counts }) => counts),
    window: {
      start: 0,
      items: groups.map(({ id }) => ({ group: id, open: false })),
    },
    groups,
  });
}

const TALLIES: Readonly<Record<string, Pushed<"list_subscribe">>> = {
  nodes: counted(6, [
    { value: "healthy", count: 5 },
    { value: "failing", count: 1 },
  ]),
  pods: podsTally(POD_TOTAL, POD_STATUSES),
  deployments: counted(12, [
    { value: "healthy", count: 9 },
    { value: "pending", count: 3 },
  ]),
  events: counted(400, [
    { value: "healthy", count: 370 },
    { value: "pending", count: 30 },
  ]),
};

const CRASHING = cause({
  finding: {
    ...cause().finding,
    detail: [
      {
        type: "text",
        text: "2 pods print CrashLoopBackOff; 3 pods still run revision 3. Oldest failing pod created ",
      },
      { type: "ago", at: "2026-12-01T10:03:00Z" },
      { type: "text", text: "." },
    ],
    logs: {
      container: "api",
      previous: true,
      lastLine: "panic: PAYMENTS_DB_URL is not set",
    },
  },
});

const SHORT = cause({
  workload: { ...CRASHING.workload, name: "web" },
  finding: {
    ...cause().finding,
    tone: "warning",
    title: "web is short of ready",
    detail: [{ type: "text", text: "2 of 3 pods are ready." }],
  },
  failing: 0,
});

const ATTENTION = attentionBatch({
  total: 2,
  causes: [CRASHING, SHORT],
});

function counting(
  stopped: Readonly<Record<string, Pushed<"list_subscribe">>> = {},
  attending: Pushed<"attention_open"> = ATTENTION,
): FakeBackend {
  const fake = createFake();
  fake.reply("attention_open", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(attending);
    });
    return fake.streams("attention_open").length;
  });
  fake.reply("list_subscribe", (query, stream) => {
    queueMicrotask(() => {
      stream.push(
        stopped[query.gvr.resource] ??
          TALLIES[query.gvr.resource] ??
          counted(0, []),
      );
    });
    return fake.streams("list_subscribe").length;
  });
  return fake;
}

const queried = (fake: FakeBackend, resource: string) =>
  fake
    .streams("list_subscribe")
    .filter(({ request }) => request.gvr.resource === resource)
    .map(({ request }) => request);

const tile = (label: string) =>
  within(screen.getByRole("region", { name: "Counts" })).getByText(label, {
    selector: "span",
  }).parentElement;
const needs = () => screen.queryByRole("region", { name: "Needs attention" });
const changed = () =>
  screen.queryByRole("region", { name: "What changed · last hour" });

test("the home shows the space's counts, asking for them without a row, and the causes that Rust folded", async () => {
  vi.setSystemTime(new Date("2026-12-01T10:15:00Z"));
  const fake = counting();
  await mountKube(fake);
  for (const resource of ["nodes", "deployments", "events"])
    expect(queried(fake, resource).pop()).toMatchObject({
      countBy: "Health",
      groupBy: null,
    });
  expect(queried(fake, "pods").pop()).toMatchObject({
    countBy: "Status",
    groupBy: { column: "Health", closed: true, toggled: [] },
  });
  expect(
    fake
      .requests("list_set_window")
      .map(({ start, end }) => `${String(start)}-${String(end)}`)
      .sort(),
  ).toEqual(["0-0", "0-0", "0-0", "0-5"]);

  expect(screen.getByRole("heading", { name: "prod-eu" })).toBeTruthy();
  expect(screen.getByText("Kubernetes v1.37.0 · 6 nodes")).toBeTruthy();
  expect(tile("Nodes")?.textContent).toBe("Nodes61 not ready");
  expect(tile("Pods")?.textContent).toBe("Pods5,000240 failing · 60 pending");
  expect(tile("Deployments")?.textContent).toBe(
    "Deployments120 failing · 3 pending",
  );
  expect(tile("Warning events")?.textContent).toBe(
    "Warning events30of 400 events",
  );

  expect(fake.requests("attention_open")).toEqual([
    { space: "prod-eu", namespaces: [] },
  ]);
  const rows = [...(needs()?.querySelectorAll("li") ?? [])];
  expect(rows.map((row) => row.querySelector("span")?.textContent)).toEqual([
    "checkout-api can't start on revision 4",
    "web is short of ready",
    "Not ready · 1 node",
    "Waiting · 60 pods",
  ]);
  const [cause] = rows;
  expect(cause?.textContent).toContain(
    "payments · 2 pods print CrashLoopBackOff; 3 pods still run revision 3. Oldest failing pod created 12m ago.",
  );
  const line = within(cause as HTMLElement).getByText(
    "panic: PAYMENTS_DB_URL is not set",
  );
  expect(line.className).toContain("font-mono");
  expect(rows[1]?.textContent).toContain("payments · 2 of 3 pods are ready.");
  expect(rows[3]?.textContent).toContain(
    "They print Pending or ContainerCreating.",
  );
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

test("a tile opens its list with its filter, and a Show the workload of a cause or the nodes that are not ready", async () => {
  const fake = counting();
  const workbench = await mountKube(fake);
  act(() => {
    fireEvent.click(
      within(screen.getByRole("region", { name: "Counts" })).getByRole(
        "button",
        { name: /^Pods/ },
      ),
    );
  });
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods?h=error");
  act(() => {
    workbench.editors.close(workbench.editors.active ?? "");
  });
  await settle(2);
  act(() => {
    fireEvent.click(
      within(screen.getByRole("region", { name: "Counts" })).getByRole(
        "button",
        { name: /^Deployments/ },
      ),
    );
  });
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/list/apps/v1/deployments?h=warn",
  );
  act(() => {
    workbench.editors.close(workbench.editors.active ?? "");
  });
  await settle(2);
  act(() => {
    fireEvent.click(
      screen.getByRole("button", {
        name: "Show",
        description: "checkout-api can't start on revision 4",
      }),
    );
  });
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object/apps/v1/deployments/payments/checkout-api",
  );
  act(() => {
    workbench.editors.close(workbench.editors.active ?? "");
  });
  await settle(2);
  act(() => {
    fireEvent.click(
      screen.getByRole("button", {
        name: "Show",
        description: "Not ready · 1 node",
      }),
    );
  });
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/list/v1/nodes?h=error",
  );
});

test("a Show of a cause opens the workload when discovery answers only after the home mounted", async () => {
  const fake = counting();
  fake.reply("resources_watch", () => null);
  const workbench = await mountKube(fake);
  const show = () =>
    screen.getByRole("button", {
      name: "Show",
      description: "checkout-api can't start on revision 4",
    });
  expect(show()).toBeTruthy();
  act(() => {
    fake.stream("resources_watch").push({
      state: "ready",
      cluster: "https://prod-eu.example:6443",
      resources: [...RESOURCES],
    });
  });
  await settle();
  act(() => {
    fireEvent.click(show());
  });
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object/apps/v1/deployments/payments/checkout-api",
  );
});

test("the Deployments tile counts the failing ones and the pending ones apart, each in its tone, and opens the failing ones", async () => {
  const fake = counting({
    deployments: counted(13, [
      { value: "healthy", count: 9 },
      { value: "failing", count: 1 },
      { value: "pending", count: 3 },
    ]),
  });
  const workbench = await mountKube(fake);
  const deployments = tile("Deployments");
  expect(deployments?.textContent).toBe("Deployments131 failing · 3 pending");
  const [failing, pending] = [
    ...(deployments?.querySelectorAll(".tabular-nums") ?? []),
  ].slice(1);
  expect(failing?.className).toContain("text-error");
  expect(pending?.className).toContain("text-warn-foreground");
  act(() => {
    fireEvent.click(
      within(screen.getByRole("region", { name: "Counts" })).getByRole(
        "button",
        { name: /^Deployments/ },
      ),
    );
  });
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/list/apps/v1/deployments?h=error",
  );
});

test("the cluster's version shows once the cluster says it, though it did not as the home opened", async () => {
  const fake = counting();
  fake.reply("resources_watch", () => null);
  fake.reject("cluster_version", new Error("no route"));
  const answer = async (discovered: Discovered) => {
    act(() => {
      fake.stream("resources_watch").push(discovered);
    });
    await settle();
  };
  const ready: Discovered = {
    state: "ready",
    cluster: "https://prod-eu.example:6443",
    resources: [...RESOURCES],
  };
  const workbench = await mountKube(fake);
  await answer({ state: "failed", error: wire("connect.other", "no route") });
  await answer(ready);
  expect(screen.getByText("6 nodes")).toBeTruthy();

  fake.reply("cluster_version", { gitVersion: "v1.37.0" });
  for (const uri of ["twigo://prod-eu/list/v1/pods", "twigo://prod-eu/home"]) {
    act(() => {
      workbench.editors.open(uri);
    });
    await settle();
  }
  expect(screen.getByText("Kubernetes v1.37.0 · 6 nodes")).toBeTruthy();
});

test("a list the credentials may not read shows – and why, never 0", async () => {
  await mountKube(
    counting({
      nodes: listBatch({
        status: { state: "forbidden", verb: "list", resource: "nodes" },
      }),
    }),
  );
  const nodes = tile("Nodes");
  if (!nodes) throw new Error("no Nodes tile");
  expect(nodes.textContent).toContain("Nodes–You may not list nodes.");
  expect(carriesCode(nodes, "server.forbidden")).toBe(true);
  expect(nodes.closest("button")).toBeNull();
  expect(tile("Pods")?.textContent).toMatch(/^Pods5,000/);
  expect(screen.getByText("Kubernetes v1.37.0")).toBeTruthy();
});

test("a list that Twigo's own code stopped says so in its tile, with its code, Report… and Reopen, which counts again", async () => {
  const fake = counting({
    nodes: listBatch({
      status: {
        state: "error",
        error: wire(
          "internal.panic",
          "Twigo stopped this list on an internal error",
        ),
      },
    }),
  });
  fake.reply("report_problem", REPORT);
  const workbench = await mountKube(fake);
  const nodes = tile("Nodes");
  if (!nodes) throw new Error("no Nodes tile");
  expect(nodes.textContent).toContain(
    "Twigo hit an internal error. This view stopped.",
  );
  expect(carriesCode(nodes, "internal.panic")).toBe(true);
  const execute = vi.spyOn(workbench.commands, "execute");
  fireEvent.click(within(nodes).getByRole("button", { name: "Report…" }));
  expect(execute.mock.calls.map(([command]) => command)).toEqual([
    "workbench.action.reportProblem",
  ]);
  const before = queried(fake, "nodes").length;
  fireEvent.click(within(nodes).getByRole("button", { name: "Reopen" }));
  await settle();
  expect(queried(fake, "nodes").length).toBeGreaterThan(before);
});

test("every Show is named by its own text, and its row's title describes it", async () => {
  await mountKube(counting());
  const shows = screen.getAllByRole("button", { name: "Show" });
  expect(shows).toHaveLength(4);
  for (const [at, title] of [
    "checkout-api can't start on revision 4",
    "web is short of ready",
    "Not ready · 1 node",
    "Waiting · 60 pods",
  ].entries()) {
    expect(
      screen.getByRole("button", { name: "Show", description: title }),
      title,
    ).toBe(shows[at]);
  }
});

const HOME = "twigo://prod-eu/home";

test("the home is the editor area's first tab, named Home, and asks Rust for its counts only while it shows", async () => {
  const fake = counting();
  const workbench = await mountKube(fake);
  expect(tabsIn("editor")).toEqual([HOME]);
  expect(workbench.editors.active).toBe(HOME);
  expect(tabOf(HOME).getAttribute("aria-label")).toBe("Home");
  expect(tabOf(HOME).textContent).toBe("");
  expect(workbench.editors.resolve(HOME)?.tooltip?.(new URL(HOME))).toBe(
    "Home of prod-eu",
  );
  expect(needs()).not.toBeNull();
  expect(queried(fake, "nodes")).toHaveLength(1);
  expect(fake.requests("list_unsubscribe")).toHaveLength(0);
  expect(fake.requests("attention_open")).toHaveLength(1);
  expect(fake.requests("attention_close")).toHaveLength(0);

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  expect(needs()).toBeNull();
  expect(tabsIn("editor")).toEqual([HOME, "twigo://prod-eu/list/v1/pods"]);
  expect(fake.requests("list_unsubscribe")).toHaveLength(4);
  expect(fake.requests("attention_close")).toEqual([1]);

  act(() => {
    workbench.editors.activate(HOME);
  });
  await settle(2);
  expect(needs()).not.toBeNull();
  expect(queried(fake, "nodes")).toHaveLength(2);
  expect(fake.requests("attention_open")).toHaveLength(2);

  act(() => {
    workbench.editors.close("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  expect(tabsIn("editor")).toEqual([HOME]);
  expect(needs()).not.toBeNull();
});

test("the home reads what needs attention in the space's namespaces, and reads it again when they change", async () => {
  const fake = counting();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["payments"],
    }));
  });
  await settle(2);
  expect(fake.requests("attention_open")).toEqual([
    { space: "prod-eu", namespaces: [] },
    { space: "prod-eu", namespaces: ["payments"] },
  ]);
  expect(fake.requests("attention_close")).toEqual([1]);
});

test("a space of several contexts has no home, and its empty editor area shows the key hints", async () => {
  const fake = counting();
  fake.contexts(context("staging"));
  fake.reply("spaces_list", [space("duo", ["prod-eu", "staging"])]);
  const workbench = await mountKube(fake);
  expect(workbench.spaces.active?.id).toBe("duo");
  expect(tabsIn("editor")).toEqual([]);
  expect(needs()).toBeNull();
  expect(screen.getByText("Go to resource")).toBeTruthy();
  expect(fake.streams("list_subscribe")).toEqual([]);
});

test("the home lists the space's recent editors, each opening again", async () => {
  const workbench = await mountKube(counting());
  expect(screen.queryByRole("region", { name: "Recent" })).toBeNull();
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  act(() => {
    workbench.editors.close("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  const recent = screen.getByRole("region", { name: "Recent" });
  fireEvent.click(within(recent).getByRole("button", { name: /^Pods/ }));
  await settle(2);
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");
});

test("a recent list is called as an extension places its kind, whatever it was called when it was open", async () => {
  const fake = counting();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      recent: [
        {
          uri: "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages",
          title: "Scenes",
        },
      ],
    }));
  });
  await settle(2);
  const recent = () =>
    within(screen.getByRole("region", { name: "Recent" })).getByRole("button")
      .textContent;
  expect(recent()).toContain("Stages");
  act(() => {
    fake.stream("extensions_watch").push(
      extensions(
        used("simulation", [
          spoken("kwok.x-k8s.io", "Stage", "stages", {
            group: "Simulation",
            title: "Acts",
          }),
        ]),
      ),
    );
  });
  await settle(2);
  expect(recent()).toContain("Acts");
});

test("a recent editor has its tab's icon, a list's by its kind and a page's its own", async () => {
  const workbench = await mountKube(counting());
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      recent: [
        { uri: "twigo://prod-eu/forwards", title: "Port forwards" },
        { uri: "twigo://prod-eu/list/v1/pods", title: "Pods" },
      ],
    }));
  });
  await settle(2);
  const recent = screen.getByRole("region", { name: "Recent" });
  const icon = (name: RegExp) =>
    within(recent)
      .getByRole("button", { name })
      .querySelector("svg")
      ?.getAttribute("class");
  expect(icon(/^Port forwards/)).toContain("lucide-arrow-left-right");
  expect(icon(/^Pods/)).toContain("lucide-box");
});

const ready = (
  attending: Pushed<"attention_open">,
  stopped: Readonly<Record<string, Pushed<"list_subscribe">>> = {},
) => counting(stopped, attending);

const ALL_WELL = {
  nodes: counted(6, [{ value: "healthy", count: 6 }]),
  pods: podsTally(40, { healthy: { Running: 40 } }),
};

test("while the attention has not listed it says so, and says that nothing needs attention only once it has", async () => {
  const fake = ready(
    attentionBatch({ status: { state: "connecting" } }),
    ALL_WELL,
  );
  await mountKube(fake);
  expect(needs()?.textContent).toBe("Needs attentionNot listed yet.");
  act(() => {
    fake.stream("attention_open").push(attentionBatch());
  });
  expect(needs()?.textContent).toBe("Needs attentionNothing needs attention.");
  expect(needs()?.querySelectorAll("li")).toHaveLength(0);
});

test("a batch of the pods' tally that moves neither what needs attention nor what changed draws neither again", async () => {
  const fake = counting();
  await mountKube(fake);
  const drawn = () => [
    vi.mocked(podsUnread).mock.calls.length,
    vi.mocked(useFits).mock.calls.length,
  ];
  const before = drawn();
  expect(tile("Pods")?.textContent).toBe("Pods5,000240 failing · 60 pending");
  act(() => {
    fake
      .stream("list_subscribe", ({ gvr }) => gvr.resource === "pods")
      .push(
        podsTally(POD_TOTAL + 1, {
          ...POD_STATUSES,
          healthy: { Running: 4701 },
        }),
      );
  });
  await settle();
  expect(tile("Pods")?.textContent).toBe("Pods5,001240 failing · 60 pending");
  expect(drawn()).toEqual(before);
});

const WAITING_ONLY = {
  nodes: counted(6, [{ value: "healthy", count: 6 }]),
  pods: podsTally(100, {
    healthy: { Running: 95 },
    pending: { Pending: 3, ContainerCreating: 2 },
  }),
};

test("pods that only wait draw a row of their own, and the section never says that nothing needs attention beside them", async () => {
  await mountKube(ready(attentionBatch(), WAITING_ONLY));
  expect(tile("Pods")?.textContent).toBe("Pods1000 failing · 5 pending");
  const rows = [...(needs()?.querySelectorAll("li") ?? [])];
  expect(rows.map((row) => row.textContent)).toEqual([
    "Waiting · 5 podsThey print Pending or ContainerCreating.Show",
  ]);
  expect(rows[0]?.querySelector("svg")?.getAttribute("class")).toContain(
    "text-warn-foreground",
  );
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

test("the row of the waiting pods opens the pods list on what the Pods tile's pending count opens", async () => {
  const workbench = await mountKube(ready(attentionBatch(), WAITING_ONLY));
  act(() => {
    fireEvent.click(
      screen.getByRole("button", {
        name: "Show",
        description: "Waiting · 5 pods",
      }),
    );
  });
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods?h=warn");
});

test("the row of the waiting pods names the three Statuses most of them print and counts the others", async () => {
  await mountKube(
    ready(attentionBatch(), {
      ...WAITING_ONLY,
      pods: podsTally(100, {
        healthy: { Running: 80 },
        pending: {
          Terminating: 5,
          "Init:0/2": 1,
          Pending: 9,
          ContainerCreating: 4,
          PodInitializing: 1,
        },
      }),
    }),
  );
  expect(needs()?.textContent).toContain(
    "They print Pending, Terminating, ContainerCreating or 2 other Statuses.",
  );
});

const rowsOf = () =>
  [...(needs()?.querySelectorAll("li") ?? [])].map((row) => row.textContent);

test("the row of the waiting pods follows the tally of the pods: their count, and the Statuses they print", async () => {
  const fake = ready(attentionBatch(), WAITING_ONLY);
  await mountKube(fake);
  expect(rowsOf()).toEqual([
    "Waiting · 5 podsThey print Pending or ContainerCreating.Show",
  ]);
  const pods = (pending: Readonly<Record<string, number>>) => {
    act(() => {
      fake
        .stream("list_subscribe", ({ gvr }) => gvr.resource === "pods")
        .push(podsTally(100, { healthy: { Running: 91 }, pending }));
    });
    return settle();
  };
  await pods({ Pending: 6, ContainerCreating: 3 });
  expect(rowsOf()).toEqual([
    "Waiting · 9 podsThey print Pending or ContainerCreating.Show",
  ]);
  await pods({ Pending: 6, Terminating: 3 });
  expect(rowsOf()).toEqual([
    "Waiting · 9 podsThey print Pending or Terminating.Show",
  ]);
});

test("the row of the nodes not ready follows the tally of the nodes", async () => {
  const fake = ready(attentionBatch(), WAITING_ONLY);
  await mountKube(fake);
  expect(rowsOf()).toHaveLength(1);
  const nodes = async (counts: readonly ValueCount[]) => {
    act(() => {
      fake
        .stream("list_subscribe", ({ gvr }) => gvr.resource === "nodes")
        .push(counted(6, counts));
    });
    await settle();
  };
  await nodes([
    { value: "healthy", count: 4 },
    { value: "failing", count: 2 },
  ]);
  expect(rowsOf()).toEqual([
    "Not ready · 2 nodesTheir kubelet reports them not ready, or stopped reporting.Show",
    "Waiting · 5 podsThey print Pending or ContainerCreating.Show",
  ]);
  await nodes([
    { value: "healthy", count: 3 },
    { value: "failing", count: 3 },
  ]);
  expect(rowsOf()[0]).toBe(
    "Not ready · 3 nodesTheir kubelet reports them not ready, or stopped reporting.Show",
  );
});

test("with no pod waiting there is no row for them", async () => {
  await mountKube(ready(attentionBatch(), ALL_WELL));
  expect(needs()?.querySelectorAll("li")).toHaveLength(0);
  expect(needs()?.textContent).toBe("Needs attentionNothing needs attention.");
});

test("while the pods are not counted the section does not say that nothing needs attention", async () => {
  await mountKube(
    ready(attentionBatch(), {
      ...ALL_WELL,
      pods: listBatch({
        status: { state: "forbidden", verb: "list", resource: "pods" },
      }),
    }),
  );
  expect(needs()?.querySelectorAll("li")).toHaveLength(0);
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

test.each([
  [1, "1 failed pod was replaced by its ReplicaSet."],
  [3, "3 failed pods were replaced by their ReplicaSets."],
])(
  "%i replaced pods are one note under the rows, with no row and no button, and all the section says where nothing else needs attention",
  async (replaced, words) => {
    await mountKube(ready(attentionBatch({ replaced }), ALL_WELL));
    expect(needs()?.textContent).toBe(`Needs attention${words}`);
    expect(needs()?.querySelectorAll("li, button")).toHaveLength(0);
  },
);

test("the note of the replaced pods stands under the rows beside the causes", async () => {
  await mountKube(
    ready(
      attentionBatch({ total: 1, causes: [CRASHING], replaced: 2 }),
      ALL_WELL,
    ),
  );
  expect(needs()?.querySelectorAll("li")).toHaveLength(1);
  expect(needs()?.textContent).toMatch(
    /Show2 failed pods were replaced by their ReplicaSets\.$/,
  );
});

test("causes that come before everything has listed show with a line that more may follow", async () => {
  await mountKube(
    ready(
      attentionBatch({
        status: { state: "syncing", loaded: 40 },
        total: 1,
        causes: [SHORT],
      }),
      ALL_WELL,
    ),
  );
  expect(needs()?.querySelectorAll("li")).toHaveLength(1);
  expect(needs()?.textContent).toContain("Still listing, more may follow.");
});

test("causes past the batch's first 20 say how many there are, and a batch that holds them all says nothing", async () => {
  const some = (count: number) =>
    Array.from({ length: count }, (_, at) => ({
      ...SHORT,
      workload: { ...SHORT.workload, name: `web-${String(at)}` },
    }));
  const fake = ready(
    attentionBatch({ total: 1035, causes: some(20) }),
    ALL_WELL,
  );
  await mountKube(fake);
  expect(needs()?.querySelectorAll("li")).toHaveLength(20);
  expect(needs()?.textContent).toContain("The first 20 of 1,035 are shown.");
  act(() => {
    fake
      .stream("attention_open")
      .push(attentionBatch({ total: 20, causes: some(20) }));
  });
  expect(needs()?.querySelectorAll("li")).toHaveLength(20);
  expect(needs()?.textContent).not.toContain("are shown");
});

async function drawsEachBatchAsRows(
  first: readonly Cause[],
  batches: readonly (readonly Cause[])[],
) {
  const fake = ready(
    attentionBatch({ total: first.length, causes: [...first] }),
    ALL_WELL,
  );
  await mountKube(fake);
  const titles = () =>
    [...(needs()?.querySelectorAll("li") ?? [])].map(
      (row) => row.querySelector("span")?.textContent,
    );
  expect(titles()).toEqual(first.map(({ finding }) => finding.title));
  for (const causes of batches) {
    act(() => {
      fake
        .stream("attention_open")
        .push(attentionBatch({ total: causes.length, causes: [...causes] }));
    });
    expect(titles()).toEqual(causes.map(({ finding }) => finding.title));
  }
}

test("causes of one kind and name in two API groups are two rows, and each batch leaves the rows of its causes and no other", async () => {
  const job = (group: string, name: string, title: string) =>
    cause({
      workload: { ...CRASHING.workload, group, kind: "Job", name },
      finding: { ...CRASHING.finding, title },
    });
  const volcano = job("batch.volcano.sh", "train", "volcano train fails");
  const batch = job("batch", "train", "batch train fails");
  const other = job("batch", "eval", "eval fails");
  await drawsEachBatchAsRows(
    [batch, volcano],
    [
      [volcano],
      [volcano, batch],
      [batch],
      [volcano, other, batch],
      [other, batch, volcano],
      [batch, volcano, other],
      [other],
    ],
  );
});

test("a Deployment made again under its name while the old one's pods fail is a row beside the old one's, and each batch leaves the rows of its causes and no other", async () => {
  const deployment = (uid: string, name: string, title: string) =>
    cause({
      uid,
      workload: { ...CRASHING.workload, name },
      finding: { ...CRASHING.finding, title },
    });
  const before = deployment(
    "uid-before",
    "checkout-api",
    "checkout-api can't start on revision 4",
  );
  const again = deployment(
    "uid-again",
    "checkout-api",
    "checkout-api is short of ready",
  );
  const other = deployment("uid-ledger", "ledger", "ledger can't start");
  await drawsEachBatchAsRows(
    [other],
    [[before, other, again], [other, again, before], [again, other], [other]],
  );
});

test("past its share the home says that failing pods are not listed, and still shows the Deployments short of ready", async () => {
  await mountKube(
    ready(
      attentionBatch({
        joined: { state: "pastShare" },
        total: 1,
        causes: [SHORT],
      }),
      ALL_WELL,
    ),
  );
  expect(needs()?.querySelectorAll("li")).toHaveLength(1);
  expect(needs()?.textContent).toContain(
    "Failing pods are not listed: the scope reads more namespaces than its share of the cluster's watches.",
  );
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

test("with the pods refused the home says why and never that nothing needs attention", async () => {
  await mountKube(
    ready(
      attentionBatch({
        joined: {
          state: "refused",
          error: wire("server.forbidden", "You may not list pods."),
        },
      }),
      ALL_WELL,
    ),
  );
  expect(needs()?.textContent).toContain(
    "Failing pods are not listed: You may not list pods.",
  );
  expect(needs()?.textContent).toContain("server.forbidden");
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

test.each([
  [
    "the pods refused and the Deployments read",
    {},
    ["Failing pods are not listed: You may not list pods."],
  ],
  [
    "the pods and the Deployments both refused",
    {
      status: {
        state: "forbidden",
        verb: "list",
        resource: "deployments",
      },
    },
    [
      "Failing pods are not listed: You may not list pods.",
      "You may not list deployments.",
    ],
  ],
  [
    "the credentials refused for every read",
    {
      status: { state: "unauthorized" },
      joined: {
        state: "refused",
        error: wire(
          "server.unauthorized",
          "The cluster does not accept the credentials.",
        ),
      },
    },
    ["The cluster does not accept the credentials."],
  ],
  [
    "the credential plugin failed for every read",
    {
      status: {
        state: "error",
        error: wire(
          "credentials.plugin-failed",
          "The credential plugin failed.",
        ),
      },
      joined: {
        state: "refused",
        error: wire(
          "credentials.plugin-failed",
          "The credential plugin failed.",
        ),
      },
    },
    ["The credential plugin failed."],
  ],
] satisfies [string, Partial<Attention>, string[]][])(
  "with %s the home says each refusal once, in a note of its own",
  async (_, rest, refusals) => {
    await mountKube(
      ready(
        attentionBatch({
          joined: {
            state: "refused",
            error: wire("server.forbidden", "You may not list pods."),
          },
          ...rest,
        }),
        ALL_WELL,
      ),
    );
    const notes = [...(needs()?.querySelectorAll("p") ?? [])].map(
      (note) => note.textContent,
    );
    expect(notes).toHaveLength(refusals.length);
    for (const [at, refusal] of refusals.entries()) {
      expect(notes[at]?.startsWith(refusal), notes[at] ?? "").toBe(true);
    }
  },
);

test("with the pods refused in some namespaces the home names them beside the causes of the others", async () => {
  await mountKube(
    ready(
      attentionBatch({
        joined: {
          state: "refusedIn",
          namespaces: ["ledger", "search"],
          error: wire("server.forbidden", "You may not list pods."),
        },
        total: 1,
        causes: [CRASHING],
      }),
      ALL_WELL,
    ),
  );
  expect(needs()?.querySelectorAll("li")).toHaveLength(1);
  expect(needs()?.textContent).toContain(
    "Failing pods of ledger, search are not listed: You may not list pods.",
  );
  expect(needs()?.textContent).toContain("server.forbidden");
});

test.each([
  [
    "causes that came before the item listed",
    { status: { state: "syncing", loaded: 40 }, total: 1, causes: [CRASHING] },
    "Still listing, more may follow.",
  ],
  [
    "nothing that has listed",
    { status: { state: "connecting" } },
    "Not listed yet.",
  ],
] satisfies [string, Partial<Attention>, string][])(
  "beside pods that were refused in some namespaces the home still says, for %s, that more may follow",
  async (_, rest, listing) => {
    await mountKube(
      ready(
        attentionBatch({
          joined: {
            state: "refusedIn",
            namespaces: ["ledger"],
            error: wire("server.forbidden", "You may not list pods."),
          },
          ...rest,
        }),
        ALL_WELL,
      ),
    );
    const notes = [...(needs()?.querySelectorAll("p") ?? [])].map(
      (note) => note.textContent,
    );
    expect(notes).toEqual([
      expect.stringContaining(
        "Failing pods of ledger are not listed: You may not list pods.",
      ),
      listing,
    ]);
  },
);

test("a Deployment list the credentials may not read says so in the section", async () => {
  await mountKube(
    ready(
      attentionBatch({
        status: { state: "forbidden", verb: "list", resource: "deployments" },
      }),
      ALL_WELL,
    ),
  );
  expect(needs()?.textContent).toContain("You may not list deployments.");
  expect(needs()?.textContent).not.toContain("Nothing needs attention");
});

const write = (rest: Partial<Change> = {}): Change => ({
  workload: CRASHING.workload,
  revision: null,
  manager: "ci-deploy",
  at: "2026-12-01T10:03:00Z",
  cause: false,
  ...rest,
});

const writes = () =>
  [...(changed()?.querySelectorAll("li") ?? [])].map((row) => row.textContent);

test("what changed lists the last hour's writes as they come, each with what, where, who and when, and marks the one before a cause", async () => {
  vi.setSystemTime(new Date("2026-12-01T10:15:00Z"));
  await mountKube(
    ready(
      attentionBatch({
        changes: {
          state: "read",
          total: 3,
          refused: null,
          writes: [
            write({
              workload: { ...CRASHING.workload, name: "web" },
              manager: "kubectl",
              at: "2026-12-01T10:12:00Z",
            }),
            write({
              revision: 4,
              manager: "kubectl-client-side-apply",
              at: "2026-12-01T10:03:00Z",
              cause: true,
            }),
            write({
              revision: 3,
              workload: {
                ...CRASHING.workload,
                kind: "StatefulSet",
                name: "db",
              },
              at: "2026-12-01T09:30:00Z",
            }),
          ],
        },
      }),
      ALL_WELL,
    ),
  );
  expect(writes()).toEqual([
    "changedweb paymentsby kubectl3m ago",
    "Pods began to fail after this change: revision 4checkout-api paymentsby kubectl-client-side-apply12m ago",
    "revision 3db paymentsby ci-deploy45m ago",
  ]);
  const [first, marked] = [...(changed()?.querySelectorAll("li") ?? [])];
  expect(marked?.getAttribute("title")).toBe(
    "Pods began to fail after this change",
  );
  expect(marked?.querySelector(".text-error")?.textContent).toContain(
    "revision 4",
  );
  expect(first?.querySelector(".text-error")).toBeNull();
  expect(changed()?.textContent).toContain(
    "The API server keeps each manager's last write only",
  );
  expect(changed()?.textContent).not.toContain("are shown");
});

test("what changed draws its rows wide only where the section has room for its longest workload whole, and folds them before it would cut one", async () => {
  await mountKube(
    ready(
      attentionBatch({
        changes: {
          state: "read",
          total: 2,
          refused: null,
          writes: [
            write(),
            write({ workload: { ...CRASHING.workload, name: "web" } }),
          ],
        },
      }),
      ALL_WELL,
    ),
  );
  const list = changed()?.querySelector("ul[data-stage]");
  const widest = changed()?.querySelector("[aria-hidden] .w-max");
  if (!list || !widest) throw new Error("no list, or no copy of the wide rows");
  expect(widest.textContent).toContain("checkout-api payments");
  expect(widest.textContent).toContain("web payments");
  const stage = (room: number) => {
    layout.resize(list, room);
    return list.getAttribute("data-stage");
  };
  layout.resize(widest, 700);
  expect(stage(800)).toBe("wide");
  expect(stage(701)).toBe("wide");
  expect(stage(690)).toBe("folded");
  expect(stage(716)).toBe("folded");
  expect(stage(720)).toBe("wide");
});

test("what changed measures each manager beside its workload, so a row folds before it cuts either, and a manager that is cut still has its words in a tooltip", async () => {
  const manager = "argocd-application-controller-of-the-platform-team";
  await mountKube(
    ready(
      attentionBatch({
        changes: {
          state: "read",
          total: 1,
          refused: null,
          writes: [write({ manager })],
        },
      }),
      ALL_WELL,
    ),
  );
  const list = changed()?.querySelector("ul[data-stage]");
  const widest = changed()?.querySelector("[aria-hidden] .w-max");
  if (!list || !widest) throw new Error("no list, or no copy of the wide rows");
  expect(widest.textContent).toBe(`checkout-api paymentsby ${manager}`);
  expect(widest.querySelector("div")?.className).toContain(
    "minmax(12rem,max-content)",
  );
  const row = list.querySelector("li");
  const shown = [...(row?.querySelectorAll("span") ?? [])].find(
    (span) => span.textContent === `by ${manager}`,
  );
  expect(shown?.getAttribute("title")).toBe(manager);
  layout.resize(widest, 900);
  layout.resize(list, 920);
  expect(list.getAttribute("data-stage")).toBe("wide");
  expect(row?.className).toContain("minmax(12rem,max-content)");
});

test("what changed gives the age of a folded row the room of the wide row's, so that a tick moves no name", async () => {
  await mountKube(
    ready(
      attentionBatch({
        changes: { state: "read", total: 1, refused: null, writes: [write()] },
      }),
      ALL_WELL,
    ),
  );
  const list = changed()?.querySelector("ul[data-stage]");
  const widest = changed()?.querySelector("[aria-hidden] .w-max");
  if (!list || !widest) throw new Error("no list, or no copy of the wide rows");
  layout.resize(widest, 700);
  layout.resize(list, 500);
  expect(list.getAttribute("data-stage")).toBe("folded");
  expect(list.querySelector("li")?.className).toContain(
    "grid-cols-[minmax(0,1fr)_4.5rem]",
  );
});

test("what changed does not call a write shown for the cause it began one of the newest", async () => {
  const fake = ready(
    attentionBatch({
      changes: {
        state: "read",
        total: 300,
        refused: null,
        writes: [write(), write({ cause: true })],
      },
    }),
    ALL_WELL,
  );
  await mountKube(fake);
  expect(changed()?.textContent).toContain(
    "2 of 300 are shown, the newest and the write before each cause.",
  );
  expect(changed()?.textContent).not.toContain("The newest");
});

test("what changed says how many of the writes it shows, and why it has none", async () => {
  const fake = ready(
    attentionBatch({
      changes: {
        state: "read",
        total: 25,
        writes: [write()],
        refused: null,
      },
    }),
    ALL_WELL,
  );
  await mountKube(fake);
  expect(changed()?.textContent).toContain("The newest 1 of 25 are shown.");
  act(() => {
    fake.stream("attention_open").push(
      attentionBatch({
        changes: { state: "read", total: 0, writes: [], refused: null },
      }),
    );
  });
  expect(changed()?.textContent).toBe(
    "What changed · last hourNo workload was written in the last hour.",
  );
  act(() => {
    fake.stream("attention_open").push(attentionBatch());
  });
  expect(changed()?.textContent).toBe("What changed · last hourNot read yet.");
  act(() => {
    fake.stream("attention_open").push(
      attentionBatch({
        changes: {
          state: "refused",
          error: wire("server.forbidden", "You may not list deployments."),
        },
      }),
    );
  });
  expect(changed()?.textContent).toContain(
    "Not read: You may not list deployments.",
  );
});

test("what changed says why writes may be missing, and not that nothing was written, where some lists were refused", async () => {
  const refused = wire(
    "server.forbidden",
    "You may not list statefulsets.apps.",
  );
  const fake = ready(
    attentionBatch({
      changes: { state: "read", total: 0, writes: [], refused },
    }),
    ALL_WELL,
  );
  await mountKube(fake);
  expect(changed()?.textContent).toContain(
    "No write was found in the lists that were read.Some writes may be missing: You may not list statefulsets.apps.",
  );
  expect(changed()?.textContent).not.toContain("No workload was written");
  act(() => {
    fake.stream("attention_open").push(
      attentionBatch({
        changes: { state: "read", total: 1, writes: [write()], refused },
      }),
    );
  });
  expect(writes()).toHaveLength(1);
  expect(changed()?.textContent).not.toContain("No write was found");
  expect(changed()?.textContent).toContain(
    "Some writes may be missing: You may not list statefulsets.apps.",
  );
});
