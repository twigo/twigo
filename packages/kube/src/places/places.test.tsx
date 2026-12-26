import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createFake,
  extensions,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Extension } from "@twigo/protocol";
import type { PlaceGroup } from "@twigo/workbench";
import { inWorkbench } from "@twigo/workbench/testing";
import { installing, kubeWorkbench, spoken, used } from "../../test/fake";
import { discovering, kind, renderPlaces, toggled } from "../../test/places";
import { PinnedLists } from "./pinned";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const PODS = kind("Pod", "", "pods", ["po"]);
const SMALL = [
  PODS,
  kind("Deployment", "apps", "deployments", ["deploy"]),
  kind("ConfigMap", "", "configmaps", ["cm"]),
  kind("Secret", "", "secrets"),
  kind("PersistentVolumeClaim", "", "persistentvolumeclaims", ["pvc"]),
  kind("ServiceAccount", "", "serviceaccounts", ["sa"]),
  kind("Node", "", "nodes", ["no"], false),
  kind("Widget", "example.com", "widgets", ["wd"]),
];

const customKinds = (count: number) =>
  Array.from({ length: count }, (_, index) =>
    kind(
      `Gadget${String(index)}`,
      index % 2 ? "b.example.com" : "a.example.com",
      `gadget${String(index)}s`,
    ),
  );

const labels = ({ places }: PlaceGroup) => places.map(({ label }) => label);

const PROVIDERS = [
  ...SMALL,
  kind("Gadget", "example.com", "gadgets"),
  kind("Cluster", "cluster.x-k8s.io", "clusters"),
  kind("Machine", "cluster.x-k8s.io", "machines"),
  kind("HTTPRoute", "gateway.networking.k8s.io", "httproutes"),
];

const inCaption = (group: string, title: string) => ({ group, title });

const CLUSTER_API = used("cluster-api", [
  spoken(
    "cluster.x-k8s.io",
    "Machine",
    "machines",
    inCaption("Cluster API", "Machines"),
  ),
  spoken(
    "cluster.x-k8s.io",
    "Cluster",
    "clusters",
    inCaption("Cluster API", "Workload Clusters"),
  ),
  spoken("", "Pod", "pods", inCaption("Cluster API", "Provider Pods")),
]);

const GATEWAY = used("gateway", [
  spoken(
    "gateway.networking.k8s.io",
    "HTTPRoute",
    "httproutes",
    inCaption("Traffic", "Routes"),
  ),
  spoken(
    "cluster.x-k8s.io",
    "Machine",
    "machines",
    inCaption("Traffic", "Hosts"),
  ),
  spoken(
    "example.com",
    "Widget",
    "widgets",
    inCaption("Cluster API", "Provider Widgets"),
  ),
]);

const rowsOf = (groups: readonly PlaceGroup[]) =>
  groups.map((group) => [group.caption, labels(group)]);

const AS_DISCOVERED = [
  ["Workloads", ["Pods", "Deployments"]],
  ["Config", ["Config Maps", "Secrets"]],
  ["Storage", ["Persistent Volume Claims"]],
  ["Access Control", ["Service Accounts"]],
  ["Cluster", ["Nodes"]],
  ["Custom Resources", ["Clusters", "Machines", "Widgets", "Gadgets"]],
];

const waited = () => act(() => vi.advanceTimersByTimeAsync(1000));

async function kindsOf(fake: FakeBackend) {
  const workbench = await kubeWorkbench(fake);
  const source = renderPlaces(workbench, "kube.kinds");
  await waited();
  return source.result.current;
}

test("home, port forwards, releases, the pinned lists and the kinds are the side bar's places, in that order", async () => {
  const workbench = await kubeWorkbench(discovering(SMALL));
  expect(workbench.views.places().map(({ id }) => id)).toEqual([
    "kube.home",
    "kube.forwards",
    "kube.releases",
    "kube.pinned",
    "kube.kinds",
  ]);
  const home = renderPlaces(workbench, "kube.home").result.current;
  expect(home.groups.flatMap((group) => group.places)).toMatchObject([
    { uri: "twigo://prod-eu/home", label: "Home" },
  ]);
  const releases = renderPlaces(workbench, "kube.releases").result.current;
  expect(releases.groups.flatMap((group) => group.places)).toMatchObject([
    {
      uri: "twigo://prod-eu/helm-list",
      label: "Helm releases",
      hint: ":helm",
    },
  ]);
  for (const id of ["kube.home", "kube.forwards", "kube.releases"]) {
    const { groups } = renderPlaces(workbench, id).result.current;
    expect(groups.map((group) => group.caption)).toEqual([undefined]);
  }
});

test("while the cluster's kinds are on their way the places that need none are there, and the kinds say they are loading", async () => {
  const fake = createFake();
  fake.reply("resources_watch", () => null);
  const workbench = await kubeWorkbench(fake);
  expect(renderPlaces(workbench, "kube.kinds").result.current).toEqual({
    groups: [],
    loading: true,
  });
  for (const id of ["kube.home", "kube.forwards", "kube.releases"]) {
    expect(renderPlaces(workbench, id).result.current.groups).toHaveLength(1);
  }
});

test.each([
  ["say why under the rows", "server.unavailable", true],
  [
    "leave what keeps every request from the cluster to the line over its views",
    "connect.refused",
    false,
  ],
] as const)("kinds that could not be read %s", async (_, code, said) => {
  const fake = createFake();
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({
      state: "failed",
      error: wire(code, "the server did not answer"),
    });
    return null;
  });
  const workbench = await kubeWorkbench(fake);
  const { groups, notice } = renderPlaces(workbench, "kube.kinds").result
    .current;
  expect(groups).toEqual([]);
  const shown = render(<>{notice}</>, { wrapper: inWorkbench(workbench) });
  expect(
    shown.container.textContent.includes("the server did not answer"),
  ).toBe(said);
});

test("each kind the cluster serves comes under its caption, open but Storage and Access Control, with its icon or its letter and the word that types it", async () => {
  const { groups } = await kindsOf(discovering(SMALL));
  expect(groups.map(({ id, caption, open }) => [id, caption, open])).toEqual([
    ["workloads", "Workloads", true],
    ["config", "Config", true],
    ["storage", "Storage", false],
    ["access", "Access Control", false],
    ["cluster", "Cluster", true],
    ["custom", "Custom Resources", true],
  ]);
  expect(groups.map(labels)).toEqual([
    ["Pods", "Deployments"],
    ["Config Maps", "Secrets"],
    ["Persistent Volume Claims"],
    ["Service Accounts"],
    ["Nodes"],
    ["Widgets"],
  ]);
  const places = groups.flatMap((group) => group.places);
  expect(places.map(({ hint }) => hint)).toEqual([
    ":po",
    ":deploy",
    ":cm",
    ":secrets",
    ":pvc",
    ":sa",
    ":no",
    ":wd",
  ]);
  expect(places[0]?.uri).toBe("twigo://prod-eu/list/v1/pods");
  expect(places.map(({ icon }) => typeof icon === "string")).toEqual([
    false,
    false,
    false,
    false,
    false,
    false,
    false,
    true,
  ]);
  expect(places[places.length - 1]?.icon).toBe("W");
});

test("built-in kinds are drawn with icons of their own, never with letters", async () => {
  const workbench = await kubeWorkbench(createFake());
  const source = renderPlaces(workbench, "kube.kinds");
  await waited();
  const { groups } = source.result.current;
  const builtIn = groups
    .filter(({ id }) => id !== "custom")
    .flatMap((group) => group.places);
  expect(builtIn.length).toBeGreaterThan(30);
  expect(
    builtIn
      .filter(({ icon }) => typeof icon === "string")
      .map(({ label }) => label),
  ).toEqual([]);
});

test("custom kinds come flat up to ten, and past that by their API groups, each folded until opened", async () => {
  const flat = await kindsOf(discovering([PODS, ...customKinds(10)]));
  expect(flat.groups[1]?.places).toHaveLength(10);
  expect(flat.groups[1]?.groups).toBeUndefined();
  cleanup();

  const workbench = await kubeWorkbench(
    discovering([PODS, ...customKinds(11)]),
  );
  const source = renderPlaces(workbench, "kube.kinds");
  await waited();
  const custom = () => source.result.current.groups[1];
  expect(custom()?.places).toEqual([]);
  expect(
    custom()?.groups?.map(({ id, caption, open, places }) => [
      id,
      caption,
      open,
      places.length,
    ]),
  ).toEqual([
    ["custom:a.example.com", "a.example.com", false, 6],
    ["custom:b.example.com", "b.example.com", false, 5],
  ]);
  source.rerender({ space: "prod-eu", folds: toggled("custom:b.example.com") });
  expect(custom()?.groups?.map(({ open }) => open)).toEqual([false, true]);
});

test("a kind an extension places stands under its caption with the title it gives, those captions first, and a kind of the built-in sections keeps its own", async () => {
  const { groups } = await kindsOf(
    installing([CLUSTER_API, GATEWAY], discovering(PROVIDERS)),
  );
  expect(rowsOf(groups)).toEqual([
    ["Cluster API", ["Machines", "Workload Clusters", "Provider Widgets"]],
    ["Traffic", ["Routes"]],
    ...AS_DISCOVERED.slice(0, -1),
    ["Custom Resources", ["Gadgets"]],
  ]);
  expect(groups[0]).toMatchObject({
    id: "extension:Cluster API",
    open: true,
  });
});

test("no kind shows until the extensions have said where it stands", async () => {
  const fake = discovering(PROVIDERS);
  const held = fake.hold("extensions_watch");
  const workbench = await kubeWorkbench(fake);
  const source = renderPlaces(workbench, "kube.kinds");
  await waited();
  expect(source.result.current).toEqual({ groups: [], loading: true });

  held.release(extensions(CLUSTER_API));
  await waited();
  expect(source.result.current.groups[0]?.caption).toBe("Cluster API");
});

test("extensions that come, change and go while the window is open move their kinds", async () => {
  const fake = discovering(PROVIDERS);
  const workbench = await kubeWorkbench(fake);
  const source = renderPlaces(workbench, "kube.kinds");
  await waited();
  const pushed = async (...installed: Extension[]) => {
    fake.stream("extensions_watch").push(extensions(...installed));
    await waited();
    return rowsOf(source.result.current.groups);
  };
  expect(rowsOf(source.result.current.groups)).toEqual(AS_DISCOVERED);
  expect(await pushed(GATEWAY)).toEqual([
    ["Traffic", ["Routes", "Hosts"]],
    ["Cluster API", ["Provider Widgets"]],
    ...AS_DISCOVERED.slice(0, -1),
    ["Custom Resources", ["Clusters", "Gadgets"]],
  ]);
  expect((await pushed(CLUSTER_API, GATEWAY))[0]).toEqual([
    "Cluster API",
    ["Machines", "Workload Clusters", "Provider Widgets"],
  ]);
  expect(await pushed()).toEqual(AS_DISCOVERED);
});

test("an extension's caption a person folded stays folded", async () => {
  const workbench = await kubeWorkbench(
    installing([CLUSTER_API], discovering(PROVIDERS)),
  );
  const { result } = renderPlaces(
    workbench,
    "kube.kinds",
    "prod-eu",
    toggled("extension:Cluster API"),
  );
  await waited();
  expect(result.current.groups[0]).toMatchObject({
    caption: "Cluster API",
    open: false,
  });
});

test("the person's own choice of a caption stands over how it starts", async () => {
  const workbench = await kubeWorkbench(discovering(SMALL));
  const { result } = renderPlaces(
    workbench,
    "kube.kinds",
    "prod-eu",
    toggled("config", "storage"),
  );
  await waited();
  const open = Object.fromEntries(
    result.current.groups.map((group) => [group.id, group.open]),
  );
  expect(open).toMatchObject({ config: false, storage: true, access: false });
});

test("a pinned list is called as the side bar calls its kind now, not as when it was pinned", async () => {
  const fake = discovering(PROVIDERS);
  const workbench = await kubeWorkbench(fake);
  const source = renderPlaces(workbench, "kube.pinned");
  const pins = new PinnedLists(workbench.spaces);
  await act(async () => {
    pins.pin("prod-eu", {
      uri: "twigo://prod-eu/list/gateway.networking.k8s.io/v1/httproutes",
      title: "Httproutes",
      detail: "",
    });
    await vi.advanceTimersByTimeAsync(0);
  });
  const label = () => source.result.current.groups[0]?.places[0]?.label;
  expect(label()).toBe("Httproutes");
  fake.stream("extensions_watch").push(extensions(GATEWAY));
  await waited();
  expect(label()).toBe("Routes");
});

test("the pinned lists come under their own caption, each with what narrows it, and none without any", async () => {
  const workbench = await kubeWorkbench(discovering(SMALL));
  const source = renderPlaces(workbench, "kube.pinned");
  expect(source.result.current.groups).toEqual([]);

  const pins = new PinnedLists(workbench.spaces);
  await act(async () => {
    pins.pin("prod-eu", {
      uri: "twigo://prod-eu/list/v1/pods?ns=payments&h=error",
      title: "Pods",
      detail: "Failing · payments",
    });
    pins.pin("prod-eu", {
      uri: "twigo://prod-eu/list/v1/pods",
      title: "Pods",
      detail: "",
    });
    pins.pin("prod-eu", {
      uri: "twigo://prod-eu/list/example.com/v1/widgets",
      title: "Widgets",
      detail: "",
    });
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(source.result.current.groups).toMatchObject([
    { id: "pinned", caption: "Pinned", open: true },
  ]);
  const places = source.result.current.groups[0]?.places ?? [];
  expect(places.map(({ uri, label, detail }) => [uri, label, detail])).toEqual([
    [
      "twigo://prod-eu/list/v1/pods?ns=payments&h=error",
      "Pods",
      "Failing · payments",
    ],
    ["twigo://prod-eu/list/v1/pods", "Pods", undefined],
    ["twigo://prod-eu/list/example.com/v1/widgets", "Widgets", undefined],
  ]);
  expect(places.map(({ icon }) => typeof icon === "string")).toEqual([
    false,
    false,
    true,
  ]);
  expect(places[2]?.icon).toBe("W");
});
