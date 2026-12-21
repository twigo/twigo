import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Resource } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import type { PlaceGroup } from "@twigo/workbench";
import { inWorkbench } from "@twigo/workbench/testing";
import { mountKube } from "../../test/fake";
import { renderPlaces, toggled } from "../../test/places";
import { PinnedLists } from "./pinned";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const kind = (
  name: string,
  group: string,
  resource: string,
  shortNames: string[] = [],
): Resource => ({
  gvr: { group, version: "v1", resource },
  kind: name,
  singular: name.toLowerCase(),
  shortNames,
  namespaced: true,
  subresources: [],
});

const PODS = kind("Pod", "", "pods", ["po"]);
const SMALL = [
  PODS,
  kind("Deployment", "apps", "deployments", ["deploy"]),
  kind("ConfigMap", "", "configmaps", ["cm"]),
  kind("Secret", "", "secrets"),
  kind("PersistentVolumeClaim", "", "persistentvolumeclaims", ["pvc"]),
  kind("ServiceAccount", "", "serviceaccounts", ["sa"]),
  kind("Node", "", "nodes", ["no"]),
  kind("Widget", "example.com", "widgets", ["wd"]),
];

/** `count` custom kinds, spread over two API groups. */
const customKinds = (count: number) =>
  Array.from({ length: count }, (_, index) =>
    kind(
      `Gadget${String(index)}`,
      index % 2 ? "b.example.com" : "a.example.com",
      `gadget${String(index)}s`,
    ),
  );

function serving(resources: readonly Resource[]): FakeBackend {
  const fake = createFake();
  fake.reply("resources_watch", (space, stream) => {
    stream.push({
      state: "ready",
      cluster: `https://${space}.example:6443`,
      resources: [...resources],
    });
    return null;
  });
  return fake;
}

const labels = ({ places }: PlaceGroup) => places.map(({ label }) => label);

async function kindsOf(fake: FakeBackend) {
  const workbench = await mountKube(fake);
  return renderPlaces(workbench, "kube.kinds").result.current;
}

test("home, port forwards, releases, the pinned lists and the kinds are the side bar's places, in that order", async () => {
  const workbench = await mountKube(serving(SMALL));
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
  const workbench = await mountKube(fake);
  expect(renderPlaces(workbench, "kube.kinds").result.current).toEqual({
    groups: [],
    loading: true,
  });
  for (const id of ["kube.home", "kube.forwards", "kube.releases"]) {
    expect(renderPlaces(workbench, id).result.current.groups).toHaveLength(1);
  }
});

test("kinds that could not be read say why under the rows", async () => {
  const fake = createFake();
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({
      state: "failed",
      error: {
        code: "connect.refused",
        kind: "unavailable",
        message: "the server did not answer",
      },
    });
    return null;
  });
  const workbench = await mountKube(fake);
  const { groups, notice } = renderPlaces(workbench, "kube.kinds").result
    .current;
  expect(groups).toEqual([]);
  const shown = render(<>{notice}</>, { wrapper: inWorkbench(workbench) });
  expect(shown.container.textContent).toContain("the server did not answer");
});

test("each kind the cluster serves comes under its caption, open but Storage and Access Control, with its icon or its letter and the word that types it", async () => {
  const { groups } = await kindsOf(serving(SMALL));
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
  const workbench = await mountKube(createFake());
  const { groups } = renderPlaces(workbench, "kube.kinds").result.current;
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
  const flat = await kindsOf(serving([PODS, ...customKinds(10)]));
  expect(flat.groups[1]?.places).toHaveLength(10);
  expect(flat.groups[1]?.groups).toBeUndefined();
  cleanup();

  const workbench = await mountKube(serving([PODS, ...customKinds(11)]));
  const source = renderPlaces(workbench, "kube.kinds");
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

test("the person's own choice of a caption stands over how it starts", async () => {
  const workbench = await mountKube(serving(SMALL));
  const { result } = renderPlaces(
    workbench,
    "kube.kinds",
    "prod-eu",
    toggled("config", "storage"),
  );
  const open = Object.fromEntries(
    result.current.groups.map((group) => [group.id, group.open]),
  );
  expect(open).toMatchObject({ config: false, storage: true, access: false });
});

test("the pinned lists come under their own caption, each with what narrows it, and none without any", async () => {
  const workbench = await mountKube(serving(SMALL));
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
