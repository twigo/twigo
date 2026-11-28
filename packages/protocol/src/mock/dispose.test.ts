import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  ListQuery,
  LogSource,
  LogView,
  ObjectParts,
  PlanRequest,
  ShellTarget,
} from "../generated";
import { Cluster, containerOf, deploymentOf } from "./cluster";
import { POD_COUNT } from "./fixtures";
import { createMockBackend, MOCK_SCENARIOS, type MockBackend } from "./index";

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
const PODS = { group: "", version: "v1", resource: "pods" };
const SHELL: ShellTarget = {
  space: SPACE,
  namespace: POD.namespace,
  pod: POD.name,
  container: containerOf(POD),
};

function listOf(resource: string, namespaced: boolean): ListQuery {
  return {
    space: SPACE,
    gvr: { group: "", version: "v1", resource },
    namespaced,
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
}

const SOURCE: LogSource = {
  containers: { type: "default" },
  pods: null,
  since: { type: "seconds", seconds: 900 },
  previous: false,
};
const VIEW: LogView = { level: "all", filter: null, search: null, range: null };
const PARTS: ObjectParts = {
  overview: true,
  manifest: true,
  events: true,
  related: true,
  usage: true,
};

async function call<T>(promise: Promise<T>): Promise<T | undefined> {
  const answer = promise.then(
    (value) => value,
    () => undefined,
  );
  await vi.advanceTimersByTimeAsync(10);
  return answer;
}

async function use(backend: MockBackend, heard: () => void) {
  for (const command of [
    "contexts_watch",
    "problems_watch",
    "approvals_watch",
    "forwards_watch",
    "kubeconfig_offers_watch",
    "shell_environment_watch",
    "keyboard_layout_watch",
  ] as const) {
    await call(backend.subscribe(command, null, heard));
  }
  await call(backend.subscribe("resources_watch", SPACE, heard));
  await call(backend.subscribe("context_auth_watch", SPACE, heard));
  await call(backend.invoke("shell_environment_retry", null));
  await call(backend.invoke("context_sign_in", SPACE));

  for (const query of [
    listOf("pods", true),
    listOf("nodes", false),
    listOf("secrets", true),
  ]) {
    const id = await call(backend.subscribe("list_subscribe", query, heard));
    if (id === undefined) continue;
    await call(
      backend.invoke("list_set_window", {
        id,
        start: 0,
        end: 20,
        metrics: true,
      }),
    );
  }
  const releases = await call(
    backend.subscribe(
      "helm_list_subscribe",
      {
        space: SPACE,
        namespaces: [],
        text: null,
        columns: null,
        sort: null,
        countBy: null,
        groupBy: null,
        values: null,
      },
      heard,
    ),
  );
  if (releases !== undefined) {
    await call(
      backend.invoke("list_set_window", {
        id: releases,
        start: 0,
        end: 20,
        metrics: false,
      }),
    );
  }
  await call(
    backend.subscribe(
      "helm_release_open",
      {
        release: { space: SPACE, namespace: "payments", name: "alpha" },
        revision: null,
        parts: { overview: true, values: true, manifest: true, history: true },
      },
      heard,
    ),
  );

  for (const object of [
    { ...PODS, namespace: POD.namespace, name: POD.name },
    {
      group: "apps",
      version: "v1",
      resource: "deployments",
      namespace: "overview",
      name: "web",
    },
  ]) {
    await call(
      backend.subscribe(
        "object_open",
        {
          object: {
            space: SPACE,
            gvr: {
              group: object.group,
              version: object.version,
              resource: object.resource,
            },
            namespaced: true,
            namespace: object.namespace,
            name: object.name,
          },
          parts: PARTS,
        },
        heard,
      ),
    );
  }
  await call(
    backend.subscribe(
      "logs_open",
      {
        target: {
          space: SPACE,
          gvr: {
            group: "apps",
            version: "v1",
            resource: "deployments",
          },
          namespace: POD.namespace,
          name: deploymentOf(POD),
        },
        source: SOURCE,
        view: VIEW,
      },
      heard,
    ),
  );

  const service = {
    space: SPACE,
    gvr: { group: "", version: "v1", resource: "services" },
    namespace: POD.namespace,
    name: `${POD.namespace}-gateway`,
  };
  const ports = await call(backend.invoke("forward_ports", service));
  if (ports !== undefined) {
    await call(
      backend.invoke("forward_start", {
        target: service,
        port: ports.default,
        local: null,
      }),
    );
  }

  const terminal = await call(
    backend.invoke("terminal_create", { context: SPACE, label: "Terminal 1" }),
  );
  if (terminal !== undefined) {
    await call(
      backend.subscribe(
        "shell_open",
        { id: terminal.id, cols: 80, rows: 24 },
        heard,
      ),
    );
    await call(
      backend.invoke("shell_input", {
        id: terminal.id,
        data: Array.from(new TextEncoder().encode("ls\r")),
      }),
    );
  }
  const shell = await call(
    backend.invoke("command_plan", {
      action: "shell",
      target: SHELL,
      kind: "shell",
    }),
  );
  if (shell !== undefined) {
    await call(
      backend.subscribe(
        "command_execute",
        { plan: shell.id, typed: SPACE },
        (event) => {
          heard();
          if (event.state === "session") {
            void backend.subscribe(
              "shell_open",
              { id: event.id, cols: 80, rows: 24 },
              heard,
            );
          }
        },
      ),
    );
  }

  const requests: PlanRequest[] = [
    {
      action: "delete",
      space: SPACE,
      targets: [
        {
          gvr: PODS,
          namespaced: true,
          namespace: POD.namespace,
          name: POD.name,
        },
      ],
    },
    { action: "unlock", context: SPACE },
    { action: "trigger", space: SPACE, namespace: "batch", name: "nightly" },
  ];
  for (const request of requests) {
    const plan = await call(backend.invoke("command_plan", request));
    if (plan === undefined) continue;
    await call(
      backend.subscribe(
        "command_execute",
        { plan: plan.id, typed: SPACE },
        heard,
      ),
    );
  }
  const preview = await call(
    backend.invoke("apply_preview", {
      space: SPACE,
      opened: null,
      edited: {
        apiVersion: "v1",
        kind: "ConfigMap",
        metadata: { name: "settings", namespace: "default" },
        data: { a: "1" },
      },
      force: false,
      drop: [],
    }),
  );
  if (preview?.state === "ready") {
    const plan = await call(
      backend.invoke("command_plan", {
        action: "apply",
        space: SPACE,
        preview: preview.id,
      }),
    );
    if (plan !== undefined) {
      await call(
        backend.subscribe(
          "command_execute",
          { plan: plan.id, typed: null },
          heard,
        ),
      );
    }
  }
  await vi.advanceTimersByTimeAsync(2000);
}

test.each(MOCK_SCENARIOS)(
  "%s: a disposed mock holds no timer and sends nothing more",
  async (scenario) => {
    let heard = 0;
    const backend = createMockBackend(scenario);
    await use(backend, () => {
      heard++;
    });
    expect(heard).toBeGreaterThan(0);
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    backend.dispose();
    expect(vi.getTimerCount()).toBe(0);
    const before = heard;
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(heard).toBe(before);
  },
);

test("a call made to a disposed mock, or pending when it was, is never answered", async () => {
  const backend = createMockBackend();
  let answered = 0;
  const count = () => {
    answered++;
  };
  void backend.invoke("spaces_list", null).then(count, count);
  backend.dispose();
  void backend.invoke("spaces_list", null).then(count, count);
  void backend.subscribe("contexts_watch", null, count).then(count, count);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(answered).toBe(0);
});
