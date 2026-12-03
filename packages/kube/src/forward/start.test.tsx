import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type Forward,
  type ForwardPorts,
  type ForwardStarted,
  type ForwardTarget,
} from "@twigo/protocol";
import {
  context,
  createFake,
  firstBatch,
  plan,
  podRow,
  POD_COLUMNS,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Workbench } from "@twigo/workbench";
import { confirmAsking } from "@twigo/workbench/testing";
import { openList } from "../../test/fake";
import {
  forward,
  forwarding,
  PODS,
  portsOf,
  refused,
  SERVICES,
} from "../../test/forward";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { forwardUri } from "../uri";

withScreenSize(1400);

const GATEWAY: ForwardTarget = {
  space: "prod-eu",
  gvr: SERVICES,
  namespace: "payments",
  name: "payments-gateway",
};
const POLICY_FILE = "/Library/Application Support/Twigo/policy.json";

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  for (const dismiss of document.querySelectorAll<HTMLElement>(
    '[data-sonner-toast] button[aria-label="Dismiss"]',
  )) {
    dismiss.click();
  }
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const gatewayPorts = (forwarded: number | null = null): ForwardPorts =>
  portsOf(
    "Service",
    [
      {
        port: 80,
        name: "http",
        appProtocol: "http",
        local: 8080,
        forward: forwarded,
      },
      { port: 9090, name: "metrics", appProtocol: "http" },
      { port: 9000, name: "grpc", appProtocol: "grpc" },
    ],
    80,
  );

const podPorts = (forwarded: number | null = null): ForwardPorts =>
  portsOf(
    "Pod",
    [{ port: 8080, name: "http", container: "app", forward: forwarded }],
    8080,
  );

async function listed(uri?: string) {
  const fake = createFake();
  const core = forwarding(fake);
  const workbench = await openList(fake, uri);
  act(() => {
    fake
      .stream("list_subscribe")
      .push(
        firstBatch(POD_COLUMNS, [
          podRow("payments-api-6d8b9c7f5-4tkzn"),
          podRow("payments-worker-5c4d9b7f6-k2m8q"),
        ]),
      );
  });
  await settle(4);
  return { workbench, fake, core };
}

function starting(
  fake: FakeBackend,
  core: ReturnType<typeof forwarding>,
  rest: Partial<Forward> = {},
) {
  fake.reply("forward_start", ({ target, port, local }): ForwardStarted => ({
    outcome: "started",
    forward: core.told(
      forward({
        id: 1,
        target,
        kind: target.gvr === PODS ? "Pod" : "Service",
        port,
        local: local ?? port,
        ...rest,
      }),
    ),
  }));
}

const grid = () => screen.getByRole("grid");
const press = (code: string, init: KeyboardEventInit = {}) => {
  fireEvent.keyDown(grid(), { code, key: code, ...init });
};
const rows = () => screen.getAllByRole("row").slice(1);
const row = (n: number): HTMLElement => {
  const found = rows()[n];
  if (!found) throw new Error(`no row ${String(n)}`);
  return found;
};
const nameOf = (row: HTMLElement | undefined) =>
  row?.querySelector('[data-column="Name"]')?.textContent ?? "";

/** Selects the first row by the keyboard and returns its pod's name. */
async function selectFirst(): Promise<string> {
  act(() => {
    grid().focus();
  });
  press("ArrowDown", { key: "ArrowDown" });
  await settle(4);
  return nameOf(rows()[0]);
}

const letter = (key: string, init: KeyboardEventInit = {}) => {
  press(`Key${key.toUpperCase()}`, { key, ...init });
};

const live = () =>
  [
    ...document.querySelectorAll<HTMLElement>(
      '[data-sonner-toast][data-removed="false"]',
    ),
  ].map((toast) => toast.textContent);

const toastButton = (name: string) => {
  const toast = document.querySelector<HTMLElement>(
    '[data-sonner-toast][data-removed="false"]',
  );
  if (!toast) throw new Error("no toast");
  return within(toast).getByRole("button", { name });
};

/** Runs the object-level command on the Service of three ports. */
function forwardGateway(
  workbench: Workbench,
  more: Record<string, unknown> = {},
) {
  return workbench.commands.execute(
    "k8s.forward.open",
    workbench.keys.lookup(null),
    { ...GATEWAY, ...more },
  );
}

async function pick(workbench: Workbench, id?: string) {
  const asking = workbench.quickAccess.session?.pick;
  if (!asking) throw new Error("nothing asks");
  act(() => {
    asking.resolve(asking.items.find((item) => item.id === id));
  });
  await settle(6);
}

const labels = (workbench: Workbench) =>
  workbench.quickAccess.session?.pick?.items.map(
    ({ label, description }) => [label, description] as const,
  );

test("f on a pod with one port asks which, and its pick starts the forward and opens its tab", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", () => podPorts(core.get(1) ? 1 : null));
  starting(fake, core);
  await selectFirst();
  letter("f");
  await settle(10);
  const [asked] = fake.requests("forward_ports");
  expect(asked).toMatchObject({
    space: "prod-eu",
    gvr: PODS,
    name: "payments-api-6d8b9c7f5-4tkzn",
  });
  expect(labels(workbench)).toEqual([
    ["http 8080 → localhost:8080", "default · app"],
  ]);
  expect(fake.requests("forward_start")).toEqual([]);
  await pick(workbench, "8080");
  expect(fake.requests("forward_start")).toEqual([
    { target: asked, port: 8080, local: null },
  ]);
  await settle(6);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
  expect(live()).toEqual([]);
});

test("f on a Service with several ports asks which, the default first, each line saying its local port", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  starting(fake, core);
  const run = forwardGateway(workbench);
  await settle(6);
  expect(labels(workbench)).toEqual([
    ["http 80 → localhost:8080", "default"],
    ["metrics 9090 → localhost:9090", undefined],
    ["grpc 9000 → localhost:9000", undefined],
  ]);
  await pick(workbench, "9090");
  await run;
  expect(fake.requests("forward_start")).toEqual([
    { target: GATEWAY, port: 9090, local: null },
  ]);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
  expect(live()).toEqual([]);
});

test("a pick that is dismissed starts nothing", async () => {
  const { workbench, fake } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench);
  await run;
  expect(fake.requests("forward_start")).toEqual([]);
  expect(workbench.editors.active).not.toMatch(/^pf:/);
});

test("a port that is forwarded already goes to its forward, never to a second", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", () => gatewayPorts(core.get(1) ? 1 : null));
  starting(fake, core);
  const first = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await first;
  act(() => {
    workbench.editors.close(forwardUri({ space: "prod-eu", id: 1 }));
  });
  await settle(4);

  const again = forwardGateway(workbench);
  await settle(6);
  const forwarded = workbench.quickAccess.session?.pick?.items[0];
  expect(forwarded?.state).toEqual({ label: "Ready", tone: "ok" });
  await pick(workbench, "80");
  await again;
  expect(fake.requests("forward_start")).toHaveLength(1);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
});

test("f on a pod whose port is forwarded asks, shows it forwarded, and its pick goes to that forward, never a second", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", () => podPorts(core.get(1) ? 1 : null));
  starting(fake, core);
  await selectFirst();
  letter("f");
  await settle(10);
  await pick(workbench, "8080");
  act(() => {
    workbench.editors.close(forwardUri({ space: "prod-eu", id: 1 }));
  });
  await settle(4);
  act(() => {
    grid().focus();
  });
  letter("f");
  await settle(10);
  expect(workbench.quickAccess.session?.pick?.items[0]?.state).toBeDefined();
  await pick(workbench, "8080");
  expect(fake.requests("forward_start")).toHaveLength(1);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
});

test("⇧F is no key and Forward Port… no command, so a pod's key asks once and no other does", async () => {
  const { workbench, fake } = await listed();
  await selectFirst();
  letter("f", { shiftKey: true });
  await settle(10);
  expect(workbench.quickAccess.session).toBeUndefined();
  expect(fake.requests("forward_ports")).toEqual([]);
  expect(
    workbench.commands
      .all()
      .filter(({ id }) => id.startsWith("k8s.resource.forward")),
  ).toHaveLength(1);
});

test.each([
  ["pods", "twigo://prod-eu/list/v1/pods", true],
  ["deployments", "twigo://prod-eu/list/apps/v1/deployments", true],
  ["jobs", "twigo://prod-eu/list/batch/v1/jobs", false],
  ["events", "twigo://prod-eu/list/v1/events", false],
])(
  "f on the %s list is offered as its kind says, in the row's menu and on the key",
  async (_kind, uri, forwardable) => {
    const { fake } = await listed(uri);
    fake.reply("forward_ports", podPorts());
    act(() => {
      grid().focus();
    });
    press("ArrowDown", { key: "ArrowDown" });
    await settle(4);
    fireEvent.contextMenu(row(0));
    await settle(4);
    const items = within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((item) => item.querySelector("span")?.textContent);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await settle(4);
    letter("f");
    await settle(6);
    expect(items.includes("Forward")).toBe(forwardable);
    expect(items.includes("Forward Port…")).toBe(false);
    expect(fake.requests("forward_ports").length > 0).toBe(forwardable);
  },
);

const APPS = { group: "apps", version: "v1" };

test.each([
  ["a Service", SERVICES, "payments-gateway", "Service", true],
  [
    "a Deployment",
    { ...APPS, resource: "deployments" },
    "payments-api",
    "Deployment",
    true,
  ],
  [
    "a ReplicaSet",
    { ...APPS, resource: "replicasets" },
    "payments-api-6d8b9c7f5",
    "ReplicaSet",
    true,
  ],
  [
    "a StatefulSet",
    { ...APPS, resource: "statefulsets" },
    "db",
    "StatefulSet",
    false,
  ],
  [
    "a DaemonSet",
    { ...APPS, resource: "daemonsets" },
    "node-exporter",
    "DaemonSet",
    false,
  ],
])(
  "f on %s asks the core for its ports, and starts one where it declares any",
  async (_name, gvr, name, kind, starts) => {
    const { workbench, fake, core } = await listed();
    if (starts) fake.reply("forward_ports", gatewayPorts());
    else {
      fake.refuse(
        "forward_ports",
        "forward.no-port",
        `${kind} ${name} declares no TCP port to forward to`,
      );
    }
    starting(fake, core);
    const target = { space: "prod-eu", gvr, namespace: "payments", name };
    const run = workbench.commands.execute(
      "k8s.forward.open",
      workbench.keys.lookup(null),
      target,
    );
    await settle(8);
    const asking = workbench.quickAccess.session?.pick;
    if (asking) await pick(workbench, asking.items[0]?.id);
    await run;
    await settle(6);
    expect(fake.requests("forward_ports")).toEqual([target]);
    expect(fake.requests("forward_start")).toHaveLength(starts ? 1 : 0);
    if (starts) {
      expect(workbench.editors.active).toBe(
        forwardUri({ space: "prod-eu", id: 1 }),
      );
    } else {
      expect(live().join("\n")).toContain(
        `${kind} ${name} declares no TCP port to forward`,
      );
    }
  },
);

test.each([
  ["a Job", { ...APPS, group: "batch", resource: "jobs" }],
  ["a ConfigMap", { group: "", version: "v1", resource: "configmaps" }],
  [
    "a Pod's Service account",
    { group: "", version: "v1", resource: "serviceaccounts" },
  ],
])(
  "f on %s asks nothing, since it has no port to forward",
  async (_name, gvr) => {
    const { workbench, fake } = await listed();
    await workbench.commands.execute(
      "k8s.forward.open",
      workbench.keys.lookup(null),
      { space: "prod-eu", gvr, namespace: "payments", name: "x" },
    );
    await settle(6);
    expect(fake.requests("forward_ports")).toEqual([]);
    expect(live()).toEqual([]);
  },
);

test("the object editors of a Service and a workload offer Forward in their header, and others do not", async () => {
  const { workbench } = await listed();
  const titleHas = async (uri: string) => {
    act(() => {
      workbench.editors.open(uri);
    });
    await settle(8);
    return screen.queryByRole("button", { name: "Forward" }) !== null;
  };
  expect(
    await titleHas(
      "twigo://prod-eu/object//v1/services/payments/payments-gateway",
    ),
  ).toBe(true);
  expect(
    await titleHas(
      "twigo://prod-eu/object/apps/v1/deployments/payments/payments-api",
    ),
  ).toBe(true);
  expect(
    await titleHas("twigo://prod-eu/object//v1/configmaps/payments/settings"),
  ).toBe(false);
  expect(
    await titleHas("twigo://prod-eu/object//v1/nodes/prod-eu-node-1"),
  ).toBe(false);
});

test("Forward in an object editor's header asks which port, and its pick starts that one", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply(
    "forward_ports",
    portsOf("Deployment", [{ port: 8080, name: "http", container: "app" }]),
  );
  starting(fake, core);
  act(() => {
    workbench.editors.open(
      "twigo://prod-eu/object/apps/v1/deployments/payments/payments-api",
    );
  });
  await settle(8);
  fireEvent.click(screen.getByRole("button", { name: "Forward" }));
  await settle(10);
  await pick(workbench, "8080");
  expect(fake.requests("forward_start")).toEqual([
    {
      target: {
        space: "prod-eu",
        gvr: { group: "apps", version: "v1", resource: "deployments" },
        namespace: "payments",
        name: "payments-api",
      },
      port: 8080,
      local: null,
    },
  ]);
});

const BUSY: ForwardStarted = {
  outcome: "busy",
  local: 80,
  why: "inUse",
  free: 8081,
};

test("a local port that is in use is not replaced: the toast offers the next, and a click takes it", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  const free = forward({ id: 1, target: GATEWAY, local: 8081 });
  fake.reply("forward_start", ({ local }): ForwardStarted =>
    local === 8081 ? { outcome: "started", forward: core.told(free) } : BUSY,
  );
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  await settle(6);
  expect(live()).toEqual([
    "PE80 is in use by another process or forward, so payments-gateway:http is not forwarded.Use 8081",
  ]);
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(fake.requests("forward_start")).toEqual([
    { target: GATEWAY, port: 80, local: null },
  ]);
  expect(workbench.editors.active).not.toMatch(/^pf:/);

  fireEvent.click(toastButton("Use 8081"));
  await settle(8);
  expect(fake.requests("forward_start")).toEqual([
    { target: GATEWAY, port: 80, local: null },
    { target: GATEWAY, port: 80, local: 8081 },
  ]);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
});

test("a start that fails opens its tab and says the target's own failure", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  starting(fake, core, {
    local: 8080,
    state: { state: "starting" },
    pod: null,
    podPort: null,
  });
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  const started = core.get(1);
  if (!started) throw new Error("no forward was started");
  core.told({
    ...started,
    state: {
      state: "failed",
      error: new IpcError(
        "forward.port-refused",
        "pod payments-gateway-6d8b9c7f5-4tkzn refused the connection to port 80: nothing listens on it",
      ),
    },
  });
  await settle(6);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
  expect(live()[0]).toMatch(
    /^PEpayments-gateway:http → 8080 failed: pod \S+ refused the connection to port 80: nothing listens on it/,
  );
});

test("a start that the mode refuses starts nothing and says so as a warning in the gate's words", async () => {
  const { workbench, fake } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  fake.refuse(
    "forward_start",
    "policy.blocked",
    `prod-eu is read-only by prod-eu in ${POLICY_FILE}, so Twigo did not send get pods/portforward in payments`,
    {
      blocked: refused("prod-eu", "payments", {
        kind: "policyFile",
        file: POLICY_FILE,
        pattern: "prod-*",
      }).blocked,
    },
  );
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  await settle(6);
  expect(fake.requests("forward_start")).toHaveLength(1);
  const [toast] = live();
  expect(toast).toMatch(
    /^PEpayments-gateway:http is not forwarded: prod-eu is read-only by prod-eu in \/Library\/Application Support\/Twigo\/policy\.json, so Twigo did not send get pods\/portforward in paymentspolicy\.blockedCopy details$/,
  );
  expect(
    document
      .querySelector('[data-sonner-toast] svg[class*="text-"]')
      ?.getAttribute("class"),
  ).toContain("text-warn");
  expect(workbench.editors.active).not.toMatch(/^pf:/);
});

test("a start that a lock the person may lift refuses offers the unlock for 15 minutes, which a policy file's lock does not", async () => {
  const { workbench, fake } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  fake.action(plan({ question: "Unlock prod-eu?", confirm: "Unlock" }), [
    { state: "done", text: "Unlocked prod-eu for 15 minutes", undoUntil: null },
  ]);
  const refusal = (source: Parameters<typeof refused>[2]) => () => {
    throw refused(
      "prod-eu",
      "payments",
      source,
      "prod-eu is read-only, so Twigo did not send it",
    );
  };
  fake.reply(
    "forward_start",
    refusal({ kind: "environment", environment: "production" }),
  );
  const start = async () => {
    const run = forwardGateway(workbench);
    await settle(6);
    await pick(workbench, "80");
    await run;
    await settle(6);
  };
  await start();
  expect(live()).toEqual([
    "PEpayments-gateway:http is not forwarded: prod-eu is read-only, so Twigo did not send itpolicy.blockedCopy detailsUnlock for 15 minutes",
  ]);
  fireEvent.click(toastButton("Unlock for 15 minutes"));
  await confirmAsking(workbench);
  await settle(6);
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  act(() => {
    fake.contexts(
      context("prod-eu", { access: unlocked(Date.now() + 15 * 60_000) }),
    );
  });
  expect(
    workbench.catalog.find("prod-eu")?.access.unlockedUntil,
  ).not.toBeNull();

  fake.reply(
    "forward_start",
    refusal({
      kind: "policyFile",
      file: "/etc/twigo/policy.json",
      pattern: "prod-*",
    }),
  );
  await start();
  expect(live()).toEqual([
    "PEpayments-gateway:http is not forwarded: prod-eu is read-only, so Twigo did not send itpolicy.blockedCopy details",
    "PEUnlocked prod-eu for 15 minutes",
  ]);
});

test("a busy port's toast that is dismissed starts nothing on the free port", async () => {
  const { workbench, fake } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  fake.reply("forward_start", BUSY);
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  await settle(6);
  expect(live()).toEqual([
    "PE80 is in use by another process or forward, so payments-gateway:http is not forwarded.Use 8081",
  ]);
  fireEvent.click(toastButton("Dismiss"));
  await settle(8);
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(fake.requests("forward_start")).toEqual([
    { target: GATEWAY, port: 80, local: null },
  ]);
  expect(workbench.editors.active).not.toMatch(/^pf:/);
  expect(live()).toEqual([]);
});

test("a start that fails for another reason than a busy port or the mode is shown, in the core's words, and opens no tab", async () => {
  const { workbench, fake } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  fake.refuse(
    "forward_start",
    "forward.cluster-unanswered",
    "the cluster does not answer",
  );
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  await settle(6);
  expect(live().join("\n")).toContain("the cluster does not answer");
  expect(workbench.editors.active).not.toMatch(/^pf:/);
  const icon = document.querySelector(
    '[data-sonner-toast] svg[class*="text-"]',
  );
  expect(icon?.getAttribute("class")).toContain("text-error");
});

test("two invocations at once ask once, and the pick makes one forward and one tab", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", podPorts());
  starting(fake, core);
  await selectFirst();
  letter("f");
  letter("f");
  await settle(10);
  await pick(workbench, "8080");
  expect(fake.requests("forward_start")).toHaveLength(1);
  expect(workbench.editors.active).toBe(
    forwardUri({ space: "prod-eu", id: 1 }),
  );
  expect(
    document.querySelectorAll('[role="tab"][aria-label*="http → 8080"]'),
  ).toHaveLength(1);
  expect(live()).toEqual([]);
});

test("a forward the mode refuses in place just after its start is told as a warning, not as a failure", async () => {
  const { workbench, fake, core } = await listed();
  fake.reply("forward_ports", gatewayPorts());
  starting(fake, core, {
    local: 8080,
    state: { state: "starting" },
    pod: null,
    podPort: null,
  });
  const run = forwardGateway(workbench);
  await settle(6);
  await pick(workbench, "80");
  await run;
  const started = core.get(1);
  if (!started) throw new Error("no forward was started");
  core.told({
    ...started,
    state: {
      state: "failed",
      error: refused(
        "prod-eu",
        "payments",
        { kind: "policyFile", file: POLICY_FILE, pattern: "prod-*" },
        `prod-eu is read-only by prod-eu in ${POLICY_FILE}, so Twigo did not send get pods/portforward in payments`,
      ),
    },
  });
  await settle(6);
  const [toast] = live();
  expect(toast).toMatch(
    /^PEpayments-gateway:http → 8080 failed: prod-eu is read-only by prod-eu in /,
  );
  const icon = document.querySelector(
    '[data-sonner-toast] svg[class*="text-"]',
  );
  expect(icon?.getAttribute("class")).toContain("text-warn");
  expect(icon?.getAttribute("class")).not.toContain("text-error");
});
