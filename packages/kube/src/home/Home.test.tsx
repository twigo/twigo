import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ValueCount } from "@twigo/protocol";
import {
  context,
  createFake,
  listBatch,
  REPORT,
  space,
  wire,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { carriesCode, tabOf, tabsIn } from "@twigo/workbench/testing";
import { POD_COUNTS, POD_TOTAL } from "../../test/cluster";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";
import { parseListUri } from "../uri";

withScreenSize();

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

const TALLIES: Readonly<Record<string, Pushed<"list_subscribe">>> = {
  nodes: counted(6, [
    { value: "Ready", count: 5 },
    { value: "NotReady", count: 1 },
  ]),
  pods: counted(POD_TOTAL, POD_COUNTS),
  deployments: counted(12, [
    { value: "healthy", count: 9 },
    { value: "pending", count: 3 },
  ]),
  events: counted(400, [
    { value: "Normal", count: 370 },
    { value: "Warning", count: 30 },
  ]),
};

function counting(
  stopped: Readonly<Record<string, Pushed<"list_subscribe">>> = {},
): FakeBackend {
  const fake = createFake();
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
const attention = () =>
  screen.queryByRole("region", { name: "Needs attention" });

test("the home shows the space's counts, asking for them without a row", async () => {
  const fake = counting();
  await mountKube(fake);
  expect(queried(fake, "nodes").pop()?.countBy).toBe("Status");
  expect(queried(fake, "pods").pop()?.countBy).toBe("Status");
  expect(queried(fake, "deployments").pop()?.countBy).toBe("Health");
  expect(queried(fake, "events").pop()?.countBy).toBe("Type");
  const windows = fake.requests("list_set_window");
  expect(windows).toHaveLength(4);
  for (const { start, end } of windows) expect([start, end]).toEqual([0, 0]);

  expect(screen.getByRole("heading", { name: "prod-eu" })).toBeTruthy();
  expect(screen.getByText("Kubernetes v1.37.0 · 6 nodes")).toBeTruthy();
  expect(tile("Nodes")?.textContent).toBe("Nodes61 not ready");
  expect(tile("Pods")?.textContent).toBe("Pods5,000240 failing · 60 pending");
  expect(tile("Deployments")?.textContent).toBe(
    "Deployments123 short of ready",
  );
  expect(tile("Warning events")?.textContent).toBe(
    "Warning events30of 400 events",
  );

  const rows = [...(attention()?.querySelectorAll("li") ?? [])].map(
    (row) => row.textContent,
  );
  expect(rows.map((row) => row.split(" · ")[0])).toEqual([
    "CrashLoopBackOff",
    "ImagePullBackOff",
    "Error",
    "Pending",
    "ContainerCreating",
    "Not ready",
    "Short of ready",
  ]);
  expect(rows[0]).toContain("· 120 pods");
});

test("a tile opens its list with its filter, and a Show the pods of one status", async () => {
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
  const [first] = screen.getAllByRole("button", { name: /^Show / });
  const status = first?.getAttribute("aria-label")?.slice("Show ".length);
  act(() => {
    if (first) fireEvent.click(first);
  });
  expect(parseListUri(workbench.editors.active ?? "x:")).toMatchObject({
    gvr: { resource: "pods" },
    text: `/^${status ?? "?"}$/`,
  });
});

test("a Deployment that fails counts with those short of ready, and the tile opens the failing ones", async () => {
  const fake = counting({
    deployments: counted(13, [
      { value: "healthy", count: 9 },
      { value: "failing", count: 1 },
      { value: "pending", count: 3 },
    ]),
  });
  const workbench = await mountKube(fake);
  expect(tile("Deployments")?.textContent).toBe(
    "Deployments134 short of ready",
  );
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
  expect(attention()).not.toBeNull();
  expect(queried(fake, "nodes")).toHaveLength(1);
  expect(fake.requests("list_unsubscribe")).toHaveLength(0);

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  expect(attention()).toBeNull();
  expect(tabsIn("editor")).toEqual([HOME, "twigo://prod-eu/list/v1/pods"]);
  expect(fake.requests("list_unsubscribe")).toHaveLength(4);

  act(() => {
    workbench.editors.activate(HOME);
  });
  await settle(2);
  expect(attention()).not.toBeNull();
  expect(queried(fake, "nodes")).toHaveLength(2);

  act(() => {
    workbench.editors.close("twigo://prod-eu/list/v1/pods");
  });
  await settle(2);
  expect(tabsIn("editor")).toEqual([HOME]);
  expect(attention()).not.toBeNull();
});

test("a space of several contexts has no home, and its empty editor area shows the key hints", async () => {
  const fake = counting();
  fake.contexts(context("staging"));
  fake.reply("spaces_list", [space("duo", ["prod-eu", "staging"])]);
  const workbench = await mountKube(fake);
  expect(workbench.spaces.active?.id).toBe("duo");
  expect(tabsIn("editor")).toEqual([]);
  expect(attention()).toBeNull();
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
