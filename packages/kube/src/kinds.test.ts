import { expect, test } from "vitest";
import RESOURCES from "../../protocol/src/testing/fixtures/resources.json";
import { pluralTitle, sections, singularTitle } from "./kinds";

test.each([
  ["Pod", "pods", "Pods"],
  ["NetworkPolicy", "networkpolicies", "Network Policies"],
  ["Ingress", "ingresses", "Ingresses"],
  [
    "HorizontalPodAutoscaler",
    "horizontalpodautoscalers",
    "Horizontal Pod Autoscalers",
  ],
  ["Endpoints", "endpoints", "Endpoints"],
  ["PriorityClass", "priorityclasses", "Priority Classes"],
  ["FooBar", "widgets", "Foo Bars"],
  ["PodMetrics", "pods", "Pod Metrics"],
  ["NodeMetrics", "nodes", "Node Metrics"],
])("%s with %s → %s", (kind, resource, title) => {
  expect(pluralTitle(kind, resource)).toBe(title);
});

test.each([
  ["Pod", "pod"],
  ["NetworkPolicy", "network policy"],
  ["HelmRelease", "Helm release"],
])("%s counts as %s, as its title's words do", (kind, words) => {
  expect(singularTitle(kind)).toBe(words);
});

test("the captions of extensions come first, in the order of their places, each with the kinds of it that the cluster serves, which leave Custom Resources", () => {
  const served = (group: string, resource: string) => ({
    gvr: { group, version: "v1", resource },
  });
  const places = new Map(
    [
      ["cluster.x-k8s.io/machines", "Cluster API"],
      ["gateway.networking.k8s.io/httproutes", "Traffic"],
      ["example.com/widgets", "Absent"],
      ["cluster.x-k8s.io/clusters", "Cluster API"],
    ].map(([key = "", group = ""]) => [key, { group, title: key }]),
  );
  const result = sections(
    [
      served("", "pods"),
      served("cluster.x-k8s.io", "clusters"),
      served("cluster.x-k8s.io", "machines"),
      served("gateway.networking.k8s.io", "httproutes"),
      served("example.com", "gadgets"),
    ],
    places,
  );
  expect(
    result.map(({ id, title, items }) => [
      id,
      title,
      items.map((item) => item.gvr.resource),
    ]),
  ).toEqual([
    ["extension:Cluster API", "Cluster API", ["machines", "clusters"]],
    ["extension:Traffic", "Traffic", ["httproutes"]],
    ["workloads", "Workloads", ["pods"]],
    ["custom", "Custom Resources", []],
  ]);
  expect(result[3]?.groups.map((group) => group.title)).toEqual([
    "example.com",
  ]);
});

test("recorded discovery fills Lens's sections, then custom groups", () => {
  const result = sections(RESOURCES, new Map());
  expect(result.map((section) => section.title)).toEqual([
    "Workloads",
    "Config",
    "Network",
    "Storage",
    "Access Control",
    "Cluster",
    "Custom Resources",
  ]);
  expect(result[result.length - 1]?.groups.map((group) => group.title)).toEqual(
    ["kwok.x-k8s.io"],
  );
  expect(result[0]?.items.map((item) => item.gvr.resource)).toEqual([
    "pods",
    "deployments",
    "daemonsets",
    "statefulsets",
    "replicasets",
    "jobs",
    "cronjobs",
  ]);
  const events = result
    .flatMap((section) => section.items)
    .filter((item) => item.gvr.resource === "events");
  expect(events.map((item) => item.gvr.group)).toEqual([""]);
});
