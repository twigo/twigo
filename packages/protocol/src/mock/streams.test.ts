import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ListQuery, ObjectParts } from "../generated";
import { ListView } from "../list";
import { LogsSession } from "../logs";
import { ObjectView } from "../object";
import { ReleaseView } from "../release";
import { Cluster, deploymentOf } from "./cluster";
import { POD_COUNT } from "./fixtures";
import { type MockScenario } from "./index";
import { createFrames, createMockBackend } from "./testing";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

const SPACE = "prod-eu";
const POD = (() => {
  const found = new Cluster(SPACE, POD_COUNT[SPACE] ?? 0, 0).pods.find(
    (candidate) => candidate.status === "Running",
  );
  if (!found) throw new Error("no running pod");
  return found;
})();
const PODS: ListQuery = {
  space: SPACE,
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
};
const PARTS: ObjectParts = {
  overview: true,
  manifest: true,
  events: true,
  related: true,
  usage: true,
};

test.each(["live", "objectPanicked", "logsPanicked"] as MockScenario[])(
  "%s: the mock numbers the batches of every stream as Rust does, and no view fails on them",
  async (scenario) => {
    const backend = createMockBackend(scenario);
    const frames = createFrames();
    const list = new ListView(backend, frames, PODS);
    list.setWindow(0, 20);
    list.setMetrics(true);
    const object = new ObjectView(
      backend,
      frames,
      {
        space: SPACE,
        gvr: PODS.gvr,
        namespaced: true,
        namespace: POD.namespace,
        name: POD.name,
      },
      PARTS,
    );
    const release = new ReleaseView(
      backend,
      frames,
      { space: SPACE, namespace: "payments", name: "alpha" },
      {
        revision: null,
        parts: { overview: true, values: true, manifest: true, history: true },
      },
    );
    const logs = new LogsSession(backend, frames, {
      target: {
        space: SPACE,
        gvr: { group: "apps", version: "v1", resource: "deployments" },
        namespace: POD.namespace,
        name: deploymentOf(POD),
      },
      source: {
        containers: { type: "default" },
        pods: null,
        since: { type: "seconds", seconds: 900 },
        previous: false,
      },
      view: { level: "all", filter: null, search: null, range: null },
    });
    logs.setWindow({ type: "tail", count: 60 });
    await vi.advanceTimersByTimeAsync(20_000);

    const statuses = [list, object, release, logs].map((view) => {
      const { status } = view.getSnapshot();
      return status.state === "error" ? status.error.code : status.state;
    });
    expect(statuses).not.toContain("internal.ipc");
    expect(list.getSnapshot().seq).toBeGreaterThan(1);
    expect(logs.getSnapshot().seq).toBeGreaterThan(0);
    for (const view of [list, object, release, logs]) view.close();
  },
);
