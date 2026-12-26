import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { KindCount, RequestOf, ViewState } from "@twigo/protocol";
import {
  context,
  listBatch,
  POD_COLUMNS,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Workbench } from "@twigo/workbench";
import { kubeWorkbench, mountKube } from "../../test/fake";
import { DEPLOYMENTS, NODES, PODS } from "../kinds";
import { listUri } from "../uri";
import { PinnedLists } from "./pinned";
import {
  AS_SHIPPED,
  discovering,
  kind,
  renderPlaces,
  toggled,
} from "../../test/places";
import { settle } from "../../test/workbench";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const CLUSTER = [
  kind("Pod", "", "pods"),
  kind("Node", "", "nodes", [], false),
  kind("Deployment", "apps", "deployments"),
  kind("StatefulSet", "apps", "statefulsets"),
  kind("DaemonSet", "apps", "daemonsets"),
  kind("Job", "batch", "jobs"),
  kind("ReplicaSet", "apps", "replicasets"),
  kind("CronJob", "batch", "cronjobs"),
  kind("ConfigMap", "", "configmaps"),
  kind("Secret", "", "secrets"),
  kind("PersistentVolumeClaim", "", "persistentvolumeclaims"),
  kind("Widget", "example.com", "widgets"),
];

const LIVE = [
  "daemonsets",
  "deployments",
  "jobs",
  "nodes",
  "pods",
  "statefulsets",
];

const counted = (count: number, whole = false): KindCount => ({
  state: "counted",
  count,
  whole,
});

const answering =
  (answers: Readonly<Record<string, KindCount>>) =>
  ({ kinds }: RequestOf<"kinds_count">): KindCount[] =>
    kinds.map(({ gvr }) => answers[gvr.resource] ?? { state: "unknown" });

const ALL_COUNTED = answering({
  replicasets: counted(7),
  cronjobs: counted(0),
  configmaps: counted(12),
  persistentvolumeclaims: counted(2),
  widgets: counted(1),
});

const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

const credentialComes = (fake: FakeBackend) =>
  act(async () => {
    fake.stream("context_auth_watch").push({
      state: "plugin",
      plugin: {
        command: "aws",
        program: "/usr/bin/aws",
        args: [],
        env: [],
        digest: "d",
        signsIn: false,
      },
      status: { state: "ready", expires: null },
    });
    await vi.advanceTimersByTimeAsync(0);
  });

const scope = (workbench: Workbench) =>
  async function narrow(namespaces: readonly string[]) {
    act(() => {
      workbench.spaces.update("prod-eu", (state) => ({ ...state, namespaces }));
    });
    await settle(1);
  };

const names = (count: number) =>
  Array.from({ length: count }, (_, index) => `ns-${String(index)}`);

interface Setup {
  readonly fake?: FakeBackend;
  readonly folds?: typeof AS_SHIPPED;
  readonly namespaces?: readonly string[];
  readonly start?: typeof mountKube;
}

async function mounted({
  fake = discovering(CLUSTER),
  folds = AS_SHIPPED,
  namespaces,
  start = kubeWorkbench,
}: Setup = {}) {
  const workbench = await start(fake);
  const narrow = scope(workbench);
  if (namespaces) await narrow(namespaces);
  const source = renderPlaces(workbench, "kube.kinds", "prod-eu", folds);
  await settle(1);

  const views = () => {
    const closed = new Set<number | undefined>(
      fake.requests("list_unsubscribe"),
    );
    return fake.streams("list_subscribe").filter(({ id }) => !closed.has(id));
  };
  const lists = () => views().map(({ request }) => request.gvr.resource);
  const push = async (
    resource: string,
    total: number,
    counts: readonly (readonly [string, number])[] = [],
    status: ViewState = { state: "ready" },
  ) => {
    const of = views().filter(
      ({ request }) => request.gvr.resource === resource,
    );
    if (of.length === 0) throw new Error(`no list of ${resource} is open`);
    act(() => {
      for (const view of of)
        view.push(
          listBatch({
            total,
            status,
            counts: counts.map(([value, count]) => ({ value, count })),
          }),
        );
    });
    await settle(1);
  };
  const groups = () => source.result.current.groups;
  const caption = (id: string) => groups().find((group) => group.id === id);
  const numbers = (label: string) =>
    groups()
      .flatMap((group) => [
        ...group.places,
        ...(group.groups ?? []).flatMap((nested) => nested.places),
      ])
      .find((place) => place.label === label)?.numbers;
  const asked = () =>
    fake
      .requests("kinds_count")
      .map(({ kinds }) => kinds.map(({ gvr }) => gvr.resource).sort());
  return {
    workbench,
    fake,
    source,
    views,
    lists: () => lists().sort(),
    push,
    caption,
    numbers,
    asked,
    narrow,
  };
}

test("only what shows is asked for: the workload lists while Workloads is open, and the totals of open captions but never of Secrets", async () => {
  const { source, views, lists, asked } = await mounted();
  expect(lists()).toEqual(LIVE);
  expect(
    views()
      .map(({ request }) => [request.gvr.resource, request.countBy])
      .sort(),
  ).toEqual([
    ["daemonsets", "Health"],
    ["deployments", "Health"],
    ["jobs", "Health"],
    ["nodes", "Health"],
    ["pods", "Health"],
    ["statefulsets", "Health"],
  ]);
  expect(asked()).toEqual([
    ["configmaps", "cronjobs", "replicasets", "widgets"],
  ]);

  source.rerender({
    space: "prod-eu",
    folds: toggled("workloads", "storage"),
  });
  await settle(1);
  expect(lists()).toEqual(["nodes", "pods"]);
  expect(asked().slice(1)).toEqual([["persistentvolumeclaims"]]);
});

test("a row says how many fail in red, else how many wait in amber, then how many there are, and a caption counts each trouble once", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { push, caption, numbers } = await mounted({ fake });
  await push("pods", 10, [
    ["healthy", 5],
    ["failing", 3],
    ["pending", 2],
  ]);
  await push("nodes", 3, [["healthy", 3]]);
  await push("deployments", 4, [
    ["failing", 1],
    ["healthy", 3],
  ]);
  await push("jobs", 2, [
    ["pending", 1],
    ["healthy", 1],
  ]);
  await push("statefulsets", 0);
  await push("daemonsets", 0);
  expect(numbers("Pods")).toEqual({
    marked: { tone: "error", count: 3, word: "failing" },
    total: 10,
  });
  expect(numbers("Nodes")).toEqual({ total: 3 });
  expect(numbers("Jobs")).toEqual({
    marked: { tone: "warn", count: 1, word: "pending" },
    total: 2,
  });
  expect(numbers("Stateful Sets")).toEqual({ total: 0 });
  expect(numbers("Replica Sets")).toEqual({ total: 7 });
  expect(numbers("Secrets")).toBeUndefined();
  expect(caption("workloads")).toMatchObject({
    numbers: { marked: { tone: "error", count: 3, word: "failing" } },
    foldsEmpty: true,
  });
  expect(caption("cluster")?.numbers).toBeUndefined();
});

test("the kinds are loading until their first numbers come, and show as soon as they do", async () => {
  const fake = discovering(CLUSTER);
  const totals = fake.hold("kinds_count");
  const { source, push } = await mounted({ fake });
  for (const resource of LIVE) await push(resource, 1);
  expect(source.result.current).toEqual({ groups: [], loading: true });

  await act(async () => {
    totals.release(Array.from({ length: 4 }, () => counted(1)));
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(source.result.current.loading).toBeUndefined();
  expect(source.result.current.groups.length).toBeGreaterThan(0);
});

test("with Workloads folded the first numbers still wait for the pods, whose failures the folded caption says", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { source, push } = await mounted({ fake, folds: toggled("workloads") });
  expect(source.result.current.loading).toBe(true);
  await push("nodes", 1);
  expect(source.result.current.loading).toBe(true);
  await push("pods", 1);
  expect(source.result.current.loading).toBeUndefined();
});

test("past a second the kinds show without their numbers", async () => {
  const { source, caption } = await mounted();
  await wait(900);
  expect(source.result.current.loading).toBe(true);
  await wait(100);
  expect(caption("workloads")?.places.length).toBeGreaterThan(0);
});

test("a caption opened later waits for its own first numbers, while the others stay, and never again", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { source, caption } = await mounted({ fake });
  await wait(1000);
  const totals = fake.hold("kinds_count");
  source.rerender({ space: "prod-eu", folds: toggled("storage") });
  expect(source.result.current.loading).toBeUndefined();
  expect(caption("storage")).toMatchObject({ open: true, places: [] });
  expect(caption("workloads")?.places.length).toBeGreaterThan(0);

  await act(async () => {
    totals.release([counted(2)]);
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(caption("storage")?.places).toMatchObject([
    { label: "Persistent Volume Claims", numbers: { total: 2 } },
  ]);
  source.rerender({ space: "prod-eu", folds: AS_SHIPPED });
  source.rerender({ space: "prod-eu", folds: toggled("storage") });
  expect(caption("storage")?.places).toHaveLength(1);
});

test("a caption opened later shows after a second without its numbers", async () => {
  const fake = discovering(CLUSTER);
  const { source, caption } = await mounted({ fake });
  await wait(1000);
  fake.hold("kinds_count");
  source.rerender({ space: "prod-eu", folds: toggled("storage") });
  await wait(900);
  expect(caption("storage")?.places).toEqual([]);
  await wait(100);
  expect(caption("storage")?.places).toHaveLength(1);
});

test("an API group of custom kinds opened later waits as a caption does", async () => {
  const many = Array.from({ length: 11 }, (_, index) =>
    kind(`Gadget${String(index)}`, "a.example.com", `gadget${String(index)}s`),
  );
  const fake = discovering([kind("Pod", "", "pods"), ...many]);
  const { source, caption } = await mounted({ fake });
  await wait(1000);
  const totals = fake.hold("kinds_count");
  source.rerender({
    space: "prod-eu",
    folds: toggled("custom:a.example.com"),
  });
  const group = () => caption("custom")?.groups?.[0];
  expect(group()).toMatchObject({ open: true, places: [] });
  await act(async () => {
    totals.release(many.map(() => counted(1)));
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(group()?.places).toHaveLength(11);
});

test("a refused kind is asked again only once the scope or the credentials change, a whole one once a scope, an unknown one at each turn", async () => {
  const fake = discovering(CLUSTER);
  fake.reply(
    "kinds_count",
    answering({
      configmaps: { state: "refused" },
      replicasets: counted(5, true),
      widgets: counted(7),
    }),
  );
  fake.reply("context_auth_watch", { state: "none" });
  const { workbench, numbers, asked, narrow } = await mounted({ fake });
  await act(() => workbench.credentials.start());
  await wait(1000);
  expect(asked()).toEqual([
    ["configmaps", "cronjobs", "replicasets", "widgets"],
  ]);
  expect(numbers("Config Maps")).toBeUndefined();
  expect(numbers("Cron Jobs")).toBeUndefined();
  expect(numbers("Replica Sets")).toEqual({ total: 5 });
  expect(numbers("Widgets")).toEqual({ total: 7 });

  await wait(60_000);
  expect(asked().slice(1)).toEqual([["cronjobs", "widgets"]]);

  await credentialComes(fake);
  expect(asked().slice(2)).toEqual([["configmaps"]]);

  await narrow(["payments"]);
  expect(asked().slice(3)).toEqual([
    ["configmaps", "cronjobs", "replicasets", "widgets"],
  ]);
});

test("a credential that comes during a turn starts another, and what the first one was refused is not taken", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("context_auth_watch", { state: "none" });
  const first = fake.hold("kinds_count");
  const { workbench, numbers, asked } = await mounted({ fake });
  await act(() => workbench.credentials.start());
  await wait(1000);
  fake.reply("kinds_count", ALL_COUNTED);
  await credentialComes(fake);
  expect(asked()).toHaveLength(2);
  await act(async () => {
    first.release(Array.from({ length: 4 }, () => ({ state: "refused" })));
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(numbers("Config Maps")).toEqual({ total: 12 });
});

test("a turn that says nothing keeps the number of its scope, without a word, and takes that of another", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { numbers, narrow } = await mounted({ fake });
  await wait(1000);
  expect(numbers("Config Maps")).toEqual({ total: 12 });

  fake.refuse("kinds_count", "server.unavailable");
  await wait(60_000);
  expect(numbers("Config Maps")).toEqual({ total: 12 });
  expect(screen.queryByText(/server\.unavailable/)).toBeNull();

  fake.reply("kinds_count", answering({}));
  await wait(60_000);
  expect(numbers("Config Maps")).toEqual({ total: 12 });

  fake.refuse("kinds_count", "server.unavailable");
  await narrow(["payments"]);
  expect(numbers("Config Maps")).toBeUndefined();

  fake.reply("kinds_count", ALL_COUNTED);
  await wait(60_000);
  expect(numbers("Config Maps")).toEqual({ total: 12 });
});

test("a turn stretches past a minute by 250 ms a request, a namespaced kind of ten namespaces being ten", async () => {
  const many = Array.from({ length: 30 }, (_, index) =>
    kind(`Gadget${String(index)}`, "a.example.com", `gadget${String(index)}s`),
  );
  const { asked } = await mounted({
    fake: discovering([kind("Pod", "", "pods"), ...many]),
    folds: toggled("custom:a.example.com"),
    namespaces: names(10),
  });
  expect(asked()).toHaveLength(1);
  await wait(74_900);
  expect(asked()).toHaveLength(1);
  await wait(200);
  expect(asked()).toHaveLength(2);
});

test("nothing is asked while the window is hidden, and as it shows again an old answer is asked at once", async () => {
  const { asked } = await mounted();
  const hidden = vi.spyOn(document, "hidden", "get");
  const see = (shown: boolean) => {
    hidden.mockReturnValue(!shown);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
  };
  see(false);
  await wait(200_000);
  expect(asked()).toHaveLength(1);
  see(true);
  expect(asked()).toHaveLength(2);
  see(false);
  see(true);
  expect(asked()).toHaveLength(2);
});

test("while the side bar is hidden nothing is read, and hiding it closes its lists", async () => {
  const { workbench, lists, asked } = await mounted();
  act(() => {
    workbench.sideBar.show(false);
  });
  await settle(1);
  expect(lists()).toEqual([]);
  await wait(200_000);
  expect(asked()).toHaveLength(1);

  act(() => {
    workbench.sideBar.show(true);
  });
  await settle(1);
  expect(lists()).toEqual(LIVE);
  expect(asked()).toHaveLength(2);
});

test("what a source no longer asks for is neither read nor counted, as once it goes", async () => {
  const { source, lists, asked } = await mounted();
  source.rerender({ space: "prod-eu", folds: toggled("workloads") });
  await settle(1);
  expect(lists()).toEqual(["nodes", "pods"]);
  source.unmount();
  expect(lists()).toEqual([]);
  await wait(200_000);
  expect(asked()).toHaveLength(1);
});

test("an answer for a scope the space has left is dropped, and the numbers before stand until their own come", async () => {
  const fake = discovering(CLUSTER);
  const totals = fake.hold("kinds_count");
  const { numbers, narrow, asked } = await mounted({ fake });
  const release = (count: number) =>
    act(async () => {
      totals.release(Array.from({ length: 4 }, () => counted(count)));
      await vi.advanceTimersByTimeAsync(0);
    });
  await release(1);
  await wait(1000);
  expect(numbers("Config Maps")).toEqual({ total: 1 });

  await narrow(["payments"]);
  await narrow(["checkout"]);
  const before = { total: 1, stale: true };
  expect(numbers("Config Maps")).toEqual(before);
  expect(asked()).toHaveLength(2);
  await release(2);
  expect(numbers("Config Maps")).toEqual(before);
  expect(
    fake.requests("kinds_count").map(({ namespaces }) => namespaces),
  ).toEqual([[], ["payments"], ["checkout"]]);
  await release(3);
  expect(numbers("Config Maps")).toEqual({ total: 3 });
});

test("a cluster that takes minutes to answer is asked one turn at a time, and still gives its numbers", async () => {
  const fake = discovering(CLUSTER);
  const totals = fake.hold("kinds_count");
  const { numbers, asked } = await mounted({ fake });
  await wait(150_000);
  expect(asked()).toHaveLength(1);
  await act(async () => {
    totals.release(Array.from({ length: 4 }, () => counted(3)));
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(numbers("Config Maps")).toEqual({ total: 3 });
  await wait(59_900);
  expect(asked()).toHaveLength(1);
  await wait(200);
  expect(asked()).toHaveLength(2);
});

test("an answer that comes once another cluster is active stands as its own shows again", async () => {
  const fake = discovering(CLUSTER);
  fake.contexts(context("qa"));
  const totals = fake.hold("kinds_count");
  const { workbench, source, numbers, asked } = await mounted({ fake });
  await wait(1000);
  const show = async (space: string) => {
    const before = asked().length;
    act(() => {
      workbench.spaces.select(space);
    });
    expect(asked()).toHaveLength(before);
    source.rerender({ space, folds: AS_SHIPPED });
    await settle(1);
  };
  await show("qa");
  await act(async () => {
    totals.release(Array.from({ length: 4 }, () => counted(1)));
    await vi.advanceTimersByTimeAsync(0);
  });
  await show("prod-eu");
  expect(numbers("Config Maps")).toEqual({ total: 1 });
  expect(asked()).toHaveLength(2);
});

test("once a context reaches another cluster nothing the one before said stands: its numbers, its count of failing pods, its version, its refusals and what the person may list", async () => {
  const fake = discovering(CLUSTER);
  fake.reply(
    "kinds_count",
    answering({ configmaps: counted(12), widgets: { state: "refused" } }),
  );
  const { workbench, source, push, numbers, asked } = await mounted({ fake });
  const card = () => workbench.spaceStatus.get("prod-eu");
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: { state: "counted", failing: 9, refused: [] },
      },
    ]);
  });
  await push("pods", 10);
  await wait(1000);
  expect(numbers("Pods")).toEqual({ total: 10 });
  expect(numbers("Config Maps")).toEqual({ total: 12 });
  expect(asked()).toHaveLength(1);
  expect(card()?.version).toBe("v1.37.0");
  const { request: counting } = fake.stream("trouble_watch");

  fake.hold("kinds_count");
  fake.reply("cluster_version", { gitVersion: "v1.38.0" });
  const reach = async (state: "pending" | "ready") => {
    act(() => {
      fake.stream("resources_watch").push({
        state,
        cluster: "https://other.example:6443",
        resources: CLUSTER,
      });
    });
    await settle(1);
  };
  await reach("pending");
  expect(source.result.current.loading).toBe(true);
  expect(card()).toEqual({
    tone: "warn",
    label: "Connecting",
  });
  expect(fake.requests("trouble_watch")).toEqual([counting, counting]);
  await reach("ready");
  expect(source.result.current.loading).toBe(true);
  expect(card()).toEqual({
    tone: "ok",
    label: "Connected",
    version: "v1.38.0",
  });
  expect(asked().slice(1)).toEqual([
    ["configmaps", "cronjobs", "replicasets", "widgets"],
  ]);
  expect(fake.requests("access_review")).toHaveLength(2);
  await wait(1000);
  expect(source.result.current.loading).toBeUndefined();
  expect(numbers("Pods")).toBeUndefined();
  expect(numbers("Config Maps")).toBeUndefined();
});

test("across a change of scope a list's numbers stay until the new list answers", async () => {
  const { push, numbers, narrow, views } = await mounted();
  await push("pods", 10);
  await wait(1000);
  await narrow(["payments"]);
  expect(
    views()
      .map(({ request }) => [request.gvr.resource, request.namespaces])
      .sort(),
  ).toEqual(
    LIVE.map((resource) => [
      resource,
      resource === "nodes" ? [] : ["payments"],
    ]),
  );
  expect(numbers("Pods")).toEqual({ total: 10, stale: true });
  await push("pods", 4);
  expect(numbers("Pods")).toEqual({ total: 4 });
});

test("a cluster shown again starts from its last numbers", async () => {
  const fake = discovering(CLUSTER);
  fake.contexts(context("qa"));
  const { workbench, source, push, numbers } = await mounted({ fake });
  await push("pods", 10);
  await wait(1000);
  act(() => {
    workbench.spaces.select("qa");
  });
  source.rerender({ space: "qa", folds: AS_SHIPPED });
  await settle(1);
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  source.rerender({ space: "prod-eu", folds: AS_SHIPPED });
  expect(source.result.current.loading).toBeUndefined();
  expect(numbers("Pods")).toEqual({ total: 10 });
});

test("the active cluster's card says how its pods stand as the row of Pods counts them, and tells as that changes", async () => {
  const { workbench, fake, push, numbers } = await mounted();
  const card = () => workbench.spaceStatus.get("prod-eu");
  const told: (string | undefined)[] = [];
  workbench.spaceStatus.changes.subscribe(() => {
    told.push(card()?.health?.words);
  });
  expect(card()?.health).toBeUndefined();
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: { state: "counted", failing: 9, refused: [] },
      },
    ]);
  });

  await push("pods", 5031, [
    ["healthy", 5027],
    ["failing", 3],
    ["pending", 1],
  ]);
  await wait(1000);
  const words = "5,031 pods, 3 failing, 1 pending";
  expect(card()?.health).toEqual({
    failing: 3,
    pending: 1,
    healthy: 5027,
    words,
  });
  expect(card()?.failing).toEqual({ count: 3, words: "3 pods failing" });
  expect(numbers("Pods")?.marked?.count).toBe(3);
  expect(told).toContain(words);

  await push("pods", 1, [["healthy", 1]]);
  expect(card()?.health?.words).toBe("1 pod");
  expect(card()?.failing).toBeUndefined();

  act(() => {
    fake.stream("resources_watch").push({
      state: "failed",
      error: wire("connect.refused", "The cluster refused the connection"),
    });
  });
  await settle(1);
  expect(card()?.health).toBeUndefined();
});

test("another cluster, and the active one while the side bar is hidden or past ten namespaces, keep the count of failing pods that is read for every cluster", async () => {
  const fake = discovering(CLUSTER);
  fake.contexts(context("qa"));
  const { workbench, push, narrow } = await mounted({ fake });
  const card = (space = "prod-eu") => workbench.spaceStatus.get(space);
  act(() => {
    fake.stream("trouble_watch").push(
      ["prod-eu", "qa"].map((space) => ({
        space,
        trouble: { state: "counted", failing: 9, refused: ["kube-system"] },
      })),
    );
  });
  await push("pods", 5, [
    ["healthy", 2],
    ["failing", 3],
  ]);
  const uncounted = "Pods of kube-system not counted: you may not list them";
  const read = { count: 9, words: "9 pods failing", uncounted };
  const live = { count: 3, words: "3 pods failing", uncounted };
  expect(card()?.failing).toEqual(live);
  expect(card("qa")?.failing).toEqual(read);
  expect(card("qa")?.health).toBeUndefined();

  const select = async (space: string) => {
    act(() => {
      workbench.spaces.select(space);
    });
    await settle(1);
  };
  await select("qa");
  expect(card()?.health).toBeUndefined();
  expect(card()?.failing).toEqual(read);
  await select("prod-eu");
  expect(card()?.failing).toEqual(live);

  const show = async (shown: boolean) => {
    act(() => {
      workbench.sideBar.show(shown);
    });
    await settle(1);
  };
  const told: unknown[] = [];
  workbench.spaceStatus.changes.subscribe(() => {
    told.push(card()?.failing);
  });
  await show(false);
  expect(card()?.health).toBeUndefined();
  expect(card()?.failing).toEqual(read);
  expect(told).toContainEqual(read);
  await show(true);
  expect(card()?.failing).toEqual(live);

  await narrow(names(11));
  expect(card()?.health).toBeUndefined();
  expect(card()?.failing).toEqual(read);
});

test("an open list of a kind says its row's numbers, also of Secrets, which are never read while it is closed", async () => {
  const fake = discovering(CLUSTER);
  const { workbench, push, numbers, caption, narrow } = await mounted({
    fake,
    start: mountKube,
  });
  act(() => {
    workbench.sideBar.show(true);
  });
  await settle(1);
  await push("pods", 10);
  await wait(1000);
  const open = async (uri: string, resource: string) => {
    act(() => {
      workbench.editors.open(uri);
    });
    await settle(1);
    return fake.stream(
      "list_subscribe",
      ({ gvr }) => gvr.resource === resource,
    );
  };

  const secrets = await open("twigo://prod-eu/list/v1/secrets", "secrets");
  act(() => {
    secrets.push(listBatch({ total: 4 }));
  });
  await settle(1);
  expect(numbers("Secrets")).toEqual({ total: 4 });
  act(() => {
    workbench.editors.close("twigo://prod-eu/list/v1/secrets");
  });
  await settle(1);
  expect(numbers("Secrets")).toBeUndefined();

  const pods = await open("twigo://prod-eu/list/v1/pods", "pods");
  const shows = async (total: number) => {
    act(() => {
      pods.push(
        listBatch({
          total,
          columns: [...POD_COLUMNS],
          counts: [
            { value: "healthy", count: 6 },
            { value: "failing", count: 1 },
          ],
        }),
      );
    });
    await settle(1);
  };
  await shows(7);
  const marked = { tone: "error", count: 1, word: "failing" };
  const said = { marked, total: 7 };
  expect(numbers("Pods")).toEqual(said);
  expect(caption("workloads")?.numbers).toEqual({ marked });
  expect(workbench.spaceStatus.get("prod-eu")?.health?.words).toBe(
    "7 pods, 1 failing",
  );

  fireEvent.click(
    within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
      "button",
      { name: /^Failing/ },
    ),
  );
  await settle(1);
  await shows(1);
  expect(numbers("Pods")).toEqual(said);

  const filter = async (text: string) => {
    fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
      target: { value: text },
    });
    await settle(1);
  };
  await filter("api");
  await shows(1);
  expect(numbers("Pods")).toEqual({ total: 10 });
  await filter("");
  expect(numbers("Pods")).toEqual({ total: 10 });
  await shows(7);
  expect(numbers("Pods")).toEqual(said);

  await narrow(["payments"]);
  expect(numbers("Pods")).toEqual({ ...said, stale: true });
  await push("pods", 3, [["healthy", 3]]);
  expect(numbers("Pods")).toEqual({ total: 3 });

  await narrow(names(11));
  await push("pods", 4, [["healthy", 4]]);
  expect(numbers("Pods")).toEqual({ total: 4 });
  expect(workbench.spaceStatus.get("prod-eu")?.health?.words).toBe("4 pods");

  const nodes = await open("twigo://prod-eu/list/v1/nodes", "nodes");
  act(() => {
    nodes.push(listBatch({ total: 2 }));
  });
  await settle(1);
  await narrow(["payments"]);
  expect(numbers("Nodes")).toEqual({ total: 2 });
});

test("the Helm releases row says its number only while its list is open", async () => {
  const fake = discovering(CLUSTER);
  const workbench = await mountKube(fake);
  const source = renderPlaces(workbench, "kube.releases");
  const place = () => source.result.current.groups[0]?.places[0];
  expect(place()?.numbers).toBeUndefined();
  act(() => {
    workbench.editors.open("twigo://prod-eu/helm-list");
  });
  await settle(1);
  act(() => {
    fake.stream("helm_list_subscribe").push(listBatch({ total: 3 }));
  });
  await settle(1);
  expect(place()?.numbers).toEqual({ total: 3 });
});

test("a pinned list is read by its own query, one narrowed to a health says only how many of it, a 0 included, Secrets are not read, and a folded caption reads none", async () => {
  const fake = discovering(CLUSTER);
  const workbench = await kubeWorkbench(fake);
  const failing = listUri({
    space: "prod-eu",
    gvr: PODS,
    namespaces: ["payments"],
    labels: "app=api",
    text: "web",
    health: "error",
  });
  const healthy = listUri({ space: "prod-eu", gvr: DEPLOYMENTS, health: "ok" });
  const secrets = listUri({
    space: "prod-eu",
    gvr: { group: "", version: "v1", resource: "secrets" },
    labels: "a=b",
  });
  act(() => {
    const pins = new PinnedLists(workbench.spaces);
    for (const uri of [failing, healthy, secrets])
      pins.pin("prod-eu", { uri, title: "Pinned", detail: "" });
  });
  await settle(1);
  const source = renderPlaces(workbench, "kube.pinned");
  await settle(1);
  const views = fake.streams("list_subscribe");
  expect(views.map(({ request }) => request)).toMatchObject([
    {
      gvr: { resource: "pods" },
      namespaces: ["payments"],
      labelSelector: "app=api",
      text: "web",
      countBy: "Health",
    },
    { gvr: { resource: "deployments" }, namespaces: [], countBy: "Health" },
  ]);

  const counts = (values: Readonly<Record<string, number>>) =>
    listBatch({
      total: 5,
      counts: Object.entries(values).map(([value, count]) => ({
        value,
        count,
      })),
    });
  act(() => {
    views[0]?.push(counts({ failing: 2, healthy: 3 }));
    views[1]?.push(counts({ healthy: 4, failing: 1 }));
  });
  await settle(1);
  const places = () => source.result.current.groups[0]?.places ?? [];
  expect(places().map(({ numbers }) => numbers)).toEqual([
    { marked: { tone: "error", count: 2, word: "failing" } },
    { marked: { tone: "ok", count: 4, word: "healthy" } },
    undefined,
  ]);

  act(() => {
    views[0]?.push(counts({ healthy: 5 }));
  });
  await settle(1);
  expect(places()[0]?.numbers).toEqual({ total: 0 });

  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["checkout"],
    }));
  });
  await settle(1);
  expect(places().map(({ numbers }) => numbers?.stale)).toEqual([
    undefined,
    true,
    undefined,
  ]);

  source.rerender({ space: "prod-eu", folds: toggled("pinned") });
  await settle(1);
  expect(fake.requests("list_unsubscribe")).toEqual(
    expect.arrayContaining(
      fake.streams("list_subscribe").map(({ id }) => id),
    ) as unknown,
  );
});

test("a closed cluster's lists are closed, and its numbers and its count of failing pods are forgotten", async () => {
  const fake = discovering(CLUSTER);
  fake.contexts(context("qa"));
  fake.reply("kinds_count", ALL_COUNTED);
  const { workbench, source, views, push, numbers } = await mounted({ fake });
  await push("pods", 10);
  await wait(1000);
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: { state: "counted", failing: 9, refused: [] },
      },
    ]);
  });
  expect(numbers("Config Maps")).toEqual({ total: 12 });
  const status = () => workbench.spaceStatus.get("prod-eu");
  expect(status()?.version).toBeDefined();
  const read = views().map(({ id }) => id);

  await act(() => workbench.spaces.close("prod-eu"));
  await settle(1);
  expect(fake.requests("list_unsubscribe")).toEqual(
    expect.arrayContaining(read),
  );
  source.rerender({ space: "qa", folds: AS_SHIPPED });
  source.rerender({ space: "prod-eu", folds: AS_SHIPPED });
  expect(source.result.current.loading).toBe(true);
  await wait(1000);
  expect(numbers("Pods")).toBeUndefined();
  expect(numbers("Config Maps")).toBeUndefined();
  expect(status()?.failing).toBeUndefined();
  expect(status()?.version).toBeUndefined();
});

test("past ten namespaces no namespaced kind is read or counted, while a kind of the cluster itself is, whatever the scope", async () => {
  const fake = discovering([
    ...CLUSTER,
    kind("Namespace", "", "namespaces", [], false),
  ]);
  fake.reply(
    "kinds_count",
    answering({ namespaces: counted(12), configmaps: counted(5) }),
  );
  const {
    workbench,
    source,
    views,
    lists,
    asked,
    push,
    caption,
    numbers,
    narrow,
  } = await mounted({ fake, namespaces: names(11) });
  expect(lists()).toEqual(["nodes"]);
  expect(asked()).toEqual([["namespaces"]]);
  expect(source.result.current.loading).toBe(true);

  const failing = listUri({ space: "prod-eu", gvr: NODES, health: "error" });
  act(() => {
    new PinnedLists(workbench.spaces).pin("prod-eu", {
      uri: failing,
      title: "Nodes",
      detail: "Failing",
    });
  });
  const pinned = renderPlaces(workbench, "kube.pinned");
  await settle(1);
  await push("nodes", 3, [
    ["healthy", 2],
    ["failing", 1],
  ]);
  const marked = { tone: "error", count: 1, word: "failing" };
  expect(numbers("Nodes")).toEqual({ marked, total: 3 });
  expect(caption("cluster")?.numbers).toEqual({ marked });
  expect(pinned.result.current.groups[0]?.places[0]?.numbers).toEqual({
    marked,
  });
  expect(numbers("Namespaces")).toEqual({ total: 12 });
  expect(numbers("Pods")).toBeUndefined();
  expect(numbers("Config Maps")).toBeUndefined();

  const read = views().map(({ id }) => id);
  await narrow(["payments"]);
  expect(views().map(({ id }) => id)).toEqual(expect.arrayContaining(read));
  expect(numbers("Nodes")).toEqual({ marked, total: 3 });
  expect(numbers("Namespaces")).toEqual({ total: 12 });
  expect(asked().slice(1).flat()).not.toContain("namespaces");
  expect(numbers("Config Maps")).toEqual({ total: 5 });
  await narrow(names(11));
  expect(numbers("Config Maps")).toBeUndefined();
});

test("the number an open list says stays in its row once the list closes, and the next turn leaves the kind out", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { workbench, numbers, asked } = await mounted({
    fake,
    start: mountKube,
  });
  act(() => {
    workbench.sideBar.show(true);
  });
  await wait(1000);
  expect(numbers("Config Maps")).toEqual({ total: 12 });
  const before = asked().length;

  const uri = "twigo://prod-eu/list/v1/configmaps";
  act(() => {
    workbench.editors.open(uri);
  });
  await wait(30_000);
  act(() => {
    fake
      .stream("list_subscribe", ({ gvr }) => gvr.resource === "configmaps")
      .push(listBatch({ total: 14 }));
  });
  await settle(1);
  expect(numbers("Config Maps")).toEqual({ total: 14 });
  act(() => {
    workbench.editors.close(uri);
  });
  await settle(1);
  expect(numbers("Config Maps")).toEqual({ total: 14 });
  await wait(30_000);
  expect(asked().slice(before)).toEqual([
    ["cronjobs", "replicasets", "widgets"],
  ]);
  expect(numbers("Config Maps")).toEqual({ total: 14 });
});

test("a kind counted whole is not asked again while its list is open, nor once it closes", async () => {
  const fake = discovering(CLUSTER);
  fake.reply(
    "kinds_count",
    answering({ configmaps: counted(12), widgets: counted(300, true) }),
  );
  const { workbench, numbers, asked } = await mounted({
    fake,
    start: mountKube,
  });
  act(() => {
    workbench.sideBar.show(true);
  });
  await wait(1000);
  const before = asked().length;
  expect(asked().flat()).toContain("widgets");

  const uri = "twigo://prod-eu/list/example.com/v1/widgets";
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(1);
  act(() => {
    fake
      .stream("list_subscribe", ({ gvr }) => gvr.resource === "widgets")
      .push(listBatch({ total: 301 }));
  });
  await wait(130_000);
  expect(numbers("Widgets")).toEqual({ total: 301 });
  act(() => {
    workbench.editors.close(uri);
  });
  await wait(130_000);
  expect(numbers("Widgets")).toEqual({ total: 301 });
  const after = asked().slice(before);
  expect(after.length).toBeGreaterThan(2);
  expect(after.flat()).not.toContain("widgets");
});

test("the number an open list says of the scope before is not taken for the new one", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("kinds_count", ALL_COUNTED);
  const { workbench, numbers, narrow } = await mounted({
    fake,
    start: mountKube,
  });
  act(() => {
    workbench.sideBar.show(true);
  });
  const uri = "twigo://prod-eu/list/v1/configmaps";
  act(() => {
    workbench.editors.open(uri);
  });
  await wait(1000);
  act(() => {
    fake
      .stream("list_subscribe", ({ gvr }) => gvr.resource === "configmaps")
      .push(listBatch({ total: 14 }));
  });
  await narrow(["payments"]);
  act(() => {
    workbench.editors.close(uri);
  });
  await settle(1);
  expect(numbers("Config Maps")).toEqual({ total: 12 });
});

test("ten namespaces are read", async () => {
  const { lists, asked } = await mounted({ namespaces: names(10) });
  expect(lists()).toEqual(LIVE);
  expect(asked()).toHaveLength(1);
});

test("of every namespace a kind is read only where the person may list it in them all, asked of the six kinds at once", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("access_review", ({ checks }) =>
    checks.map(({ resource }) => resource !== "pods"),
  );
  const { fake: core, lists, numbers } = await mounted({ fake });
  expect(core.requests("access_review")).toMatchObject([
    {
      space: "prod-eu",
      namespace: null,
      checks: expect.arrayContaining([
        expect.objectContaining({ verb: "list", resource: "pods" }),
      ]) as unknown,
    },
  ]);
  expect(core.requests("access_review")[0]?.checks).toHaveLength(6);
  expect(lists()).toEqual(LIVE.filter((resource) => resource !== "pods"));
  expect(numbers("Pods")).toBeUndefined();
});

test("an access review that fails is asked again after a minute, and reads nothing till then", async () => {
  const fake = discovering(CLUSTER);
  fake.refuse("access_review", "server.unavailable");
  const { lists } = await mounted({ fake });
  expect(lists()).toEqual([]);
  fake.reply("access_review", ({ checks }) => checks.map(() => true));
  await wait(60_000);
  expect(lists()).toEqual(LIVE);
});

test("no access review is asked while the window is hidden", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const fake = discovering(CLUSTER);
  fake.hold("kinds_count");
  const { lists } = await mounted({ fake });
  expect(fake.requests("access_review")).toEqual([]);
  hidden.mockReturnValue(false);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await settle(1);
  expect(fake.requests("access_review")).toHaveLength(1);
  expect(lists()).toEqual(LIVE);
});

test("a list the cluster refuses gives no number, which is no zero", async () => {
  const { push, numbers } = await mounted();
  await push("pods", 3);
  await wait(1000);
  await push("pods", 0, [], {
    state: "forbidden",
    verb: "list",
    resource: "pods",
  });
  expect(numbers("Pods")).toBeUndefined();
});

test("a list that failed is read again once a credential comes", async () => {
  const fake = discovering(CLUSTER);
  fake.reply("context_auth_watch", { state: "none" });
  const { workbench, views, push, numbers } = await mounted({ fake });
  await act(() => workbench.credentials.start());
  await push("pods", 0, [], {
    state: "error",
    error: {
      code: "server.unavailable",
      kind: "unavailable",
      message: "no answer",
    },
  });
  const before = views().find(({ request }) => request.gvr.resource === "pods");
  await credentialComes(fake);
  await settle(1);
  expect(
    views().find(({ request }) => request.gvr.resource === "pods"),
  ).not.toBe(before);
  await push("pods", 2);
  await wait(1000);
  expect(numbers("Pods")).toEqual({ total: 2 });
});
