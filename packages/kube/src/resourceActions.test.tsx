import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { AccessQuery, ClusterVersion, ResourceRef } from "@twigo/protocol";
import {
  ACCESS,
  context,
  createFake,
  plan,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import type { Lookup } from "@twigo/workbench";
import { tabsIn, toastWords } from "@twigo/workbench/testing";
import { serving } from "../test/cluster";
import { debugging } from "../test/debug";
import { mountKube, openList } from "../test/fake";
import { hoverIcons, settle } from "../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { CURSOR_REST_MS, REFUSED_MS } from "./capabilities";
import { canShell } from "./exec/kinds";
import { canForward } from "./forward/kinds";
import { logsKind } from "./logs/entries";
import { LIST_URI } from "./selection";

const screenSize = withScreenSize(1400);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

test("l on a row opens its logs through k8s.logs.open", async () => {
  const workbench = await openList(
    serving(createFake()),
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  const execute = vi.spyOn(workbench.commands, "execute");
  const main = screen.getAllByRole("grid")[0];
  if (!main) throw new Error("a list of deployments");
  act(() => {
    main.focus();
  });
  fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
  await settle(2);
  fireEvent.keyDown(main, { code: "KeyL", key: "l" });
  await settle(4);
  expect(execute).toHaveBeenCalledWith(
    "k8s.logs.open",
    expect.anything(),
    expect.objectContaining({
      space: "prod-eu",
      gvr: { group: "apps", version: "v1", resource: "deployments" },
    }),
  );
  expect(tabsIn("panel")).toEqual([
    expect.stringMatching(/^twigo:\/\/prod-eu\/logs\/apps\/v1\/deployments\//),
  ]);
});

test("s on a pod's row opens its shell through k8s.shell.open, and means nothing on a deployment's", async () => {
  const fake = serving(createFake());
  fake.reply("shell_containers", {
    containers: ["app", "sidecar"],
    default: "app",
  });
  const pods = await openList(fake, "twigo://prod-eu/list/v1/pods");
  const execute = vi.spyOn(pods.commands, "execute");
  const grid = screen.getAllByRole("grid")[0];
  if (!grid) throw new Error("a list of pods");
  act(() => {
    grid.focus();
  });
  fireEvent.keyDown(grid, { code: "KeyJ", key: "j" });
  await settle(2);
  fireEvent.keyDown(grid, { code: "KeyS", key: "s" });
  await settle(4);
  expect(execute).toHaveBeenCalledWith(
    "k8s.shell.open",
    expect.anything(),
    expect.objectContaining({
      space: "prod-eu",
      gvr: { group: "", version: "v1", resource: "pods" },
      kind: "shell",
    }),
  );
  cleanup();

  const deployments = await openList(
    serving(createFake()),
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  const other = vi.spyOn(deployments.commands, "execute");
  const list = screen.getAllByRole("grid")[0];
  if (!list) throw new Error("a list of deployments");
  act(() => {
    list.focus();
  });
  fireEvent.keyDown(list, { code: "KeyJ", key: "j" });
  await settle(2);
  fireEvent.keyDown(list, { code: "KeyS", key: "s" });
  await settle(4);
  expect(
    other.mock.calls.filter(([command]) => command.startsWith("k8s.shell.")),
  ).toEqual([]);
});

async function shiftD(uri: string, script?: (fake: FakeBackend) => void) {
  const fake = cluster();
  script?.(fake);
  const workbench = await openInStaging(fake, uri);
  const main = await selectFirst();
  const execute = vi.spyOn(workbench.commands, "execute");
  fireEvent.keyDown(main, { code: "KeyD", key: "D", shiftKey: true });
  await settle(4);
  return execute.mock.calls.map(([command]) => command);
}

test("⇧D opens a pod's debug form, drains a node, and means nothing on a deployment", async () => {
  expect(await shiftD("twigo://staging/list/v1/pods", debugging)).toEqual([
    "k8s.resource.debug",
    "k8s.debug.open",
  ]);
  expect(tabsIn("panel")).toEqual([
    expect.stringMatching(/^twigo:\/\/staging\/debug\/[^/]+\/[^/]+$/),
  ]);
  cleanup();
  expect(
    await shiftD("twigo://staging/list/v1/nodes", (fake) => {
      fake.action(plan({ question: "Drain it?" }));
    }),
  ).toEqual(["k8s.node.drain"]);
  cleanup();
  expect(await shiftD("twigo://staging/list/apps/v1/deployments")).toEqual([]);
});

test("a debug container needs the patch, the attach and the shell RBAC refuses, in that order", async () => {
  const workbench = await mountKube();
  const pod = (refused: readonly string[]) =>
    rowOf(
      "pods",
      "Pod",
      Object.fromEntries(
        refused.map((verb) => [`resource.capability.${verb}`, false]),
      ),
    );
  const patch =
    "You may not patch pods/ephemeralcontainers, which the edit and admin roles do not name";
  for (const [refused, reason] of [
    [[], undefined],
    [["patch/ephemeralcontainers", "get/exec"], patch],
    [["patch"], undefined],
    [
      ["get/attach", "get/exec"],
      "You may not get pods/attach; Twigo needs get, kubectl's SPDY only create",
    ],
    [
      ["create/exec"],
      "From Kubernetes 1.35 a debug container also needs create on pods/exec",
    ],
  ] as const) {
    const lookup = pod(refused);
    const asks: Lookup = (key) =>
      key === "cluster.streamNeedsCreate" ? true : lookup(key);
    expect(workbench.commands.reason("k8s.resource.debug", asks)).toBe(reason);
    expect(workbench.commands.enabled("k8s.resource.debug", asks)).toBe(
      reason === undefined,
    );
  }
});

test("⌘⌫ on a row asks the bus to delete it, and its dialog names the cluster", async () => {
  const fake = cluster();
  fake.action(
    plan({
      context: { name: "staging", environment: "staging", mode: "guarded" },
      friction: { kind: "typed", text: "staging" },
      question: "Delete pod auth-api-1 from staging?",
    }),
  );
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(2);
  act(() => {
    workbench.editors.open("twigo://staging/list/v1/pods");
  });
  await settle();
  const run = vi.spyOn(workbench.operations, "run");
  const main = screen.getAllByRole("grid")[0];
  if (!main) throw new Error("a list of pods");
  act(() => {
    main.focus();
  });
  fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
  await settle(2);
  fireEvent.keyDown(main, { code: "Backspace", key: "Backspace" });
  await settle(2);
  expect(run).not.toHaveBeenCalled();
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(4);
  expect(run).toHaveBeenCalledWith(
    {
      action: "delete",
      space: "staging",
      targets: [
        expect.objectContaining({
          gvr: { group: "", version: "v1", resource: "pods" },
          namespaced: true,
        }) as unknown,
      ],
    },
    expect.objectContaining({ icon: expect.anything() as unknown }),
  );
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toMatch(
    /^STStaging.*staging.*Delete pod .+ from staging\?/,
  );
  expect(screen.getByLabelText("Type staging to confirm")).toBeTruthy();
});

const READS = ["get", "list", "watch"];

function cluster(): FakeBackend {
  const fake = serving(createFake());
  fake.contexts(
    context("staging", { access: ACCESS.staging, color: "orange" }),
  );
  return fake;
}

function viewer(): FakeBackend {
  const fake = cluster();
  reviews(fake, ({ checks }) => checks.map(({ verb }) => READS.includes(verb)));
  return fake;
}

async function openInStaging(fake: FakeBackend, uri: string) {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(2);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(30);
  return workbench;
}

function reviews(
  fake: FakeBackend,
  answer: (query: AccessQuery) => boolean[] | Promise<boolean[]>,
) {
  fake.reply("access_review", answer);
}

async function selectFirst(): Promise<HTMLElement> {
  const main = screen.getAllByRole("grid")[0];
  if (!main) throw new Error("a list");
  act(() => {
    main.focus();
  });
  fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
  await settle(4);
  return main;
}

test("a person RBAC lets only read sees the writes disabled", async () => {
  for (const [fake, allowed] of [
    [viewer(), false],
    [cluster(), true],
  ] as const) {
    const workbench = await openInStaging(
      fake,
      "twigo://staging/list/apps/v1/deployments",
    );
    const main = await selectFirst();
    const lookup = workbench.keys.lookup(main);
    for (const command of [
      "k8s.resource.delete",
      "k8s.resource.scale",
      "k8s.resource.restart",
    ]) {
      expect(workbench.commands.enabled(command, lookup), command).toBe(
        allowed,
      );
    }
    expect(workbench.commands.enabled("k8s.resource.yaml", lookup)).toBe(true);
    cleanup();
  }
});

const STREAMS = [
  {
    command: "k8s.resource.shell",
    subresource: "exec",
    noun: "a shell",
  },
  {
    command: "k8s.resource.attach",
    subresource: "attach",
    noun: "an attach",
  },
  {
    command: "k8s.resource.forward",
    subresource: "portforward",
    noun: "a forward",
  },
] as const;

const ASKS: ClusterVersion = { gitVersion: "v1.37.3", streamNeedsCreate: true };
const NOT: ClusterVersion = { gitVersion: "v1.34.2" };

test.each(STREAMS)(
  "$command needs get, and create where the server asks it, as RBAC says",
  async ({ command, subresource, noun }) => {
    const get = `You may not get pods/${subresource}; Twigo needs get, kubectl's SPDY only create`;
    const create = `From Kubernetes 1.35 ${noun} also needs create on pods/${subresource}`;
    const cases: [ClusterVersion | Error, string[], string | undefined][] = [
      [ASKS, [], undefined],
      [ASKS, ["get"], get],
      [ASKS, ["create"], create],
      [ASKS, ["get", "create"], get],
      [NOT, ["create"], undefined],
      [NOT, ["get"], get],
      [new Error("no answer"), ["create"], undefined],
    ];
    for (const [version, refused, reason] of cases) {
      const fake = cluster();
      if (version instanceof Error) fake.reject("cluster_version", version);
      else fake.reply("cluster_version", version);
      reviews(fake, ({ checks }) =>
        checks.map(
          ({ resource, subresource: asked, verb }) =>
            !(
              resource === "pods" &&
              asked === subresource &&
              refused.includes(verb)
            ),
        ),
      );
      const workbench = await openInStaging(
        fake,
        "twigo://staging/list/v1/pods",
      );
      const lookup = workbench.keys.lookup(await selectFirst());
      const said = `${JSON.stringify(version instanceof Error ? version.message : version)} refusing ${refused.join(" and ")}`;
      expect(workbench.commands.enabled(command, lookup), said).toBe(
        reason === undefined,
      );
      expect(workbench.commands.reason(command, lookup), said).toBe(reason);
      cleanup();
    }
  },
);

test("a pod's page draws Shell disabled, saying why, where the server asks create of a stream and RBAC refuses it", async () => {
  for (const [version, enabled] of [
    [ASKS, false],
    [NOT, true],
  ] as const) {
    const fake = cluster();
    fake.reply("cluster_version", version);
    reviews(fake, ({ checks }) => checks.map(({ verb }) => verb !== "create"));
    await openInStaging(
      fake,
      "twigo://staging/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk",
    );
    const shell = within(
      screen.getByRole("toolbar", { name: "Pod actions" }),
    ).getByRole("button", { name: "Shell" });
    expect(
      shell.getAttribute("aria-disabled") === "true",
      version.gitVersion,
    ).toBe(!enabled);
    cleanup();
  }
});

test("⇧S asks for the replicas in quick access and scales to what is typed", async () => {
  const workbench = await openInStaging(
    cluster(),
    "twigo://staging/list/apps/v1/deployments",
  );
  const run = vi
    .spyOn(workbench.operations, "run")
    .mockResolvedValue({ state: "done" });
  const main = await selectFirst();
  fireEvent.keyDown(main, { code: "KeyS", key: "S", shiftKey: true });
  await settle(2);
  const ask = workbench.quickAccess.session?.ask;
  expect(ask?.prompt).toMatch(/^Scale deployment \S+, now at \d+$/);
  expect(ask?.validate("-1")).toBe("Type a count of replicas: 0 or more");
  act(() => {
    workbench.quickAccess.setValue("7");
    workbench.quickAccess.submit();
  });
  await settle(2);
  expect(run).toHaveBeenCalledWith(
    expect.objectContaining({ action: "scale", space: "staging", replicas: 7 }),
    expect.objectContaining({ icon: expect.anything() as unknown }),
  );
});

test("⌘⌫ with marked rows deletes those rows", async () => {
  const workbench = await openInStaging(
    cluster(),
    "twigo://staging/list/v1/pods",
  );
  const run = vi
    .spyOn(workbench.operations, "run")
    .mockResolvedValue({ state: "done" });
  const main = await selectFirst();
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  fireEvent.keyDown(main, { code: "ArrowDown", key: "ArrowDown" });
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  await settle(2);
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(run).toHaveBeenCalledOnce();
  const [request] = run.mock.calls[0] ?? [];
  expect(request).toMatchObject({ action: "delete", space: "staging" });
  expect(request?.action === "delete" && request.targets).toHaveLength(2);
  expect(workbench.keys.lookup(main)("listMarked")).toBe(false);

  run.mockResolvedValueOnce({ state: "cancelled" });
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  await settle(2);
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(workbench.keys.lookup(main)("listMarked")).toBe(true);

  run.mockResolvedValueOnce({ state: "failed" });
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(workbench.keys.lookup(main)("listMarked")).toBe(true);

  run.mockResolvedValueOnce({ state: "stopped" });
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(workbench.keys.lookup(main)("listMarked")).toBe(false);
});

const INITIAL_REPEAT_MS = 500;
const KEY_REPEAT_MS = 90;

test("a held key asks about the row it moves to first, the row of its first repeat and the row it stops on, and about each row that it rests on", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/v1/pods");
  const main = await selectFirst();
  const before = fake.requests("access_review").length;
  const asked = () =>
    fake
      .requests("access_review")
      .slice(before)
      .map((query) =>
        query.checks.flatMap(({ name }) => (name === null ? [] : [name])),
      );
  fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
  await act(() => vi.advanceTimersByTimeAsync(INITIAL_REPEAT_MS));
  for (let repeat = 0; repeat < 4; repeat++) {
    fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
    await act(() => vi.advanceTimersByTimeAsync(KEY_REPEAT_MS));
  }
  await act(() => vi.advanceTimersByTimeAsync(CURSOR_REST_MS));
  await settle(2);
  const stopped = screen
    .getAllByRole("row")
    .find((row) => row.getAttribute("aria-selected") === "true");
  const [pressed, repeated, last, ...more] = asked();
  expect(more).toEqual([]);
  expect(new Set(pressed).size).toBe(1);
  expect(new Set(repeated).size).toBe(1);
  expect(new Set(last).size).toBe(1);
  expect(new Set([pressed?.[0], repeated?.[0], last?.[0]]).size).toBe(3);
  expect(stopped?.textContent).toContain(last?.[0]);

  for (let press = 0; press < 2; press++) {
    fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
    await act(() => vi.advanceTimersByTimeAsync(CURSOR_REST_MS));
    await settle(2);
  }
  expect(asked()).toHaveLength(5);
});

test("a move after the cursor rested asks at once, so a delete the cluster refuses is disabled before ⌘⌫ can send it", async () => {
  const workbench = await openInStaging(
    viewer(),
    "twigo://staging/list/apps/v1/deployments",
  );
  const run = vi
    .spyOn(workbench.operations, "run")
    .mockResolvedValue({ state: "done" });
  const main = await selectFirst();
  const deletable = () =>
    workbench.commands.enabled(
      "k8s.resource.delete",
      workbench.keys.lookup(main),
    );
  expect(deletable()).toBe(false);
  fireEvent.keyDown(main, { code: "KeyJ", key: "j" });
  await settle(1);
  const enabled = deletable();
  fireEvent.keyDown(main, {
    code: "Backspace",
    key: "Backspace",
    metaKey: true,
  });
  await settle(2);
  expect(enabled).toBe(false);
  expect(run).not.toHaveBeenCalled();
});

test("a list asks for its capability keys again when the catalog lists the contexts anew", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/apps/v1/deployments");
  await selectFirst();
  const reviews = () => fake.requests("access_review").length;
  const before = reviews();
  act(() => {
    fake.contexts(
      context("staging", { access: ACCESS.development, color: "green" }),
    );
  });
  await settle(4);
  expect(reviews()).toBeGreaterThan(before);
});

test("a Job that ended offers neither Suspend nor Resume", async () => {
  const workbench = await openInStaging(
    cluster(),
    "twigo://staging/list/batch/v1/jobs",
  );
  const job = (state: Record<string, boolean>) => (key: string) =>
    ({
      "resource.group": "batch",
      "resource.kind": "Job",
      "resource.capability.patch": true,
      "resource.selected": true,
      ...state,
    })[key];
  const enabled = (state: Record<string, boolean>) => [
    workbench.commands.enabled("k8s.resource.suspend", job(state)),
    workbench.commands.enabled("k8s.resource.resume", job(state)),
  ];
  expect(enabled({ "resource.suspended": false })).toEqual([true, false]);
  expect(enabled({ "resource.suspended": true })).toEqual([false, true]);
  expect(
    enabled({ "resource.suspended": false, "resource.ended": true }),
  ).toEqual([false, false]);
  expect(
    enabled({ "resource.suspended": true, "resource.ended": true }),
  ).toEqual([false, false]);
});

test("the delete of marked rows asks for those rows, not the selected one", async () => {
  const fake = cluster();
  const workbench = await openInStaging(fake, "twigo://staging/list/v1/pods");
  const asked: AccessQuery[] = [];
  let refused: string | null = null;
  reviews(fake, (query) => {
    asked.push(query);
    return query.checks.map(
      (check) => !(check.verb === "delete" && check.name === refused),
    );
  });
  const main = await selectFirst();
  const first = asked
    .flatMap((query) => query.checks)
    .find((check) => check.verb === "delete" && check.name !== null)?.name;
  expect(first).toEqual(expect.any(String));
  refused = first ?? null;
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  fireEvent.keyDown(main, { code: "ArrowDown", key: "ArrowDown" });
  await settle(4);
  const lookup = workbench.keys.lookup(main);
  expect(workbench.commands.enabled("k8s.resource.deleteMarked", lookup)).toBe(
    false,
  );
  expect(workbench.commands.enabled("k8s.resource.delete", lookup)).toBe(true);
});

test("the delete of marked rows goes by what is marked, not by the selected row", async () => {
  const workbench = await mountKube();
  const enabled = (marked: string, selected: string) => {
    const values: Record<string, string | boolean> = {
      listMarked: true,
      "marked.group": marked,
      "marked.resource.capability.delete": true,
      "resource.group": selected,
    };
    return workbench.commands.enabled(
      "k8s.resource.deleteMarked",
      (key) => values[key],
    );
  };
  expect(enabled("", "helm.sh")).toBe(true);
  expect(enabled("helm.sh", "")).toBe(false);
});

test("a row moved onto from one whose delete was refused may be deleted while its own review is out", async () => {
  const fake = cluster();
  const workbench = await openInStaging(fake, "twigo://staging/list/v1/pods");
  let refused: string | null = null;
  let held = false;
  reviews(fake, (query) => {
    if (held) return new Promise<boolean[]>(() => undefined);
    return query.checks.map((check) => {
      if (check.verb === "delete" && check.name !== null)
        refused ??= check.name;
      return !(check.verb === "delete" && check.name === refused);
    });
  });
  const main = await selectFirst();
  await settle(4);
  const lookup = () => workbench.keys.lookup(main);
  expect(workbench.commands.enabled("k8s.resource.delete", lookup())).toBe(
    false,
  );
  held = true;
  fireEvent.keyDown(main, { code: "ArrowDown", key: "ArrowDown" });
  await settle(4);
  expect(workbench.commands.enabled("k8s.resource.delete", lookup())).toBe(
    true,
  );
});

test("marked rows marked again after their marks were cleared are asked about again", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/v1/pods");
  const main = await selectFirst();
  const marked = () =>
    fake
      .requests("access_review")
      .filter(
        ({ checks }) => checks.length === 1 && checks[0]?.verb === "delete",
      ).length;
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  await settle(4);
  const once = marked();
  expect(once).toBeGreaterThan(0);
  fireEvent.keyDown(main, { code: "Escape", key: "Escape" });
  await settle(4);
  fireEvent.keyDown(main, { code: "KeyX", key: "x" });
  await settle(4);
  expect(marked()).toBeGreaterThan(once);
});

function rowOf(
  resource: string,
  kind: string,
  state: Record<string, boolean> = {},
): Lookup {
  const [group = "", plural = resource] = resource.includes("/")
    ? resource.split("/")
    : ["", resource];
  const gvr = { group, version: "v1", resource: plural };
  const values: Record<string, string | boolean> = {
    "resource.selected": true,
    "resource.group": group,
    "resource.kind": kind,
    "resource.logs": logsKind(gvr) !== undefined,
    "resource.shell": canShell(gvr),
    "resource.forward": canForward(gvr),
    "resource.scalable": [
      "deployments",
      "statefulsets",
      "replicasets",
    ].includes(plural),
    ...state,
  };
  return (key) =>
    key in values
      ? values[key]
      : key.startsWith("resource.capability.") || key.startsWith("capability.");
}

test("each kind pins its verbs in their order, and the rest go into More with Delete last in its own group, in the error tone", async () => {
  const workbench = await mountKube();
  const pins = (row: Lookup) =>
    workbench
      .actions("resource/details", row)
      .flat()
      .filter((action) => action.pinned)
      .map((action) => action.label);
  const kinds: [Lookup, string[]][] = [
    [rowOf("pods", "Pod"), ["Logs", "Shell", "Forward"]],
    [rowOf("apps/deployments", "Deployment"), ["Logs", "Restart", "Scale…"]],
    [rowOf("apps/statefulsets", "StatefulSet"), ["Logs", "Restart", "Scale…"]],
    [rowOf("apps/daemonsets", "DaemonSet"), ["Logs", "Restart"]],
    [rowOf("batch/cronjobs", "CronJob"), ["Trigger", "Suspend"]],
    [
      rowOf("batch/cronjobs", "CronJob", { "resource.suspended": true }),
      ["Trigger", "Resume"],
    ],
    [rowOf("nodes", "Node"), ["Cordon", "Drain"]],
    [
      rowOf("nodes", "Node", { "resource.cordoned": true }),
      ["Uncordon", "Drain"],
    ],
    [rowOf("services", "Service"), ["Forward"]],
    [rowOf("apps/replicasets", "ReplicaSet"), ["Forward"]],
    [rowOf("batch/jobs", "Job"), []],
    [rowOf("configmaps", "ConfigMap"), []],
  ];
  for (const [row, pinned] of kinds) {
    expect(pins(row)).toEqual(pinned);
    const groups = workbench.actions("resource/details", row);
    const last = groups[groups.length - 1];
    expect(last?.map(({ label, danger }) => ({ label, danger }))).toEqual([
      { label: "Delete", danger: true },
    ]);
    expect(
      groups
        .flat()
        .filter(({ id }) =>
          ["k8s.resource.yaml", "k8s.resource.openEditor"].includes(id),
        ),
    ).toEqual([]);
  }
});

test("a pinned write RBAC refuses stays in its place, disabled, saying why, and the context menu leaves it out", async () => {
  const workbench = await mountKube();
  const refused = rowOf("apps/deployments", "Deployment", {
    "resource.capability.patch": false,
    "resource.capability.patch/scale": false,
    "resource.capability.delete": false,
  });
  const shown = workbench
    .actions("resource/details", refused)
    .flat()
    .map(({ label, pinned, disabled, reason }) => ({
      label,
      pinned: pinned === true,
      disabled,
      reason,
    }));
  expect(shown.filter(({ pinned }) => pinned)).toEqual([
    { label: "Logs", pinned: true, disabled: false, reason: undefined },
    {
      label: "Restart",
      pinned: true,
      disabled: true,
      reason: "You may not restart it",
    },
    {
      label: "Scale…",
      pinned: true,
      disabled: true,
      reason: "You may not scale it",
    },
  ]);
  expect(shown[shown.length - 1]).toEqual({
    label: "Delete",
    pinned: false,
    disabled: true,
    reason: "You may not delete it",
  });
  expect(
    workbench
      .actions("resource/context", refused)
      .flat()
      .map(({ label }) => label)
      .filter((label) => ["Restart", "Scale…", "Delete"].includes(label)),
  ).toEqual([]);
});

const GATE = {
  context: "prod-eu",
  mode: "read-only",
  source: { kind: "environment", environment: "production" },
  class: "write",
  reason: "mode",
  verb: "patch",
  target: "deployments in payments",
} as const;

function refusing(): FakeBackend {
  const fake = serving(createFake());
  fake.refuse(
    "command_plan",
    "policy.blocked",
    "prod-eu is read-only (production), so Twigo did not send patch deployments in payments",
    { blocked: GATE },
  );
  return fake;
}

test("a write the context's mode holds, clicked in the details' row, reaches the gate, whose refusal offers the unlock, and runs no further", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = refusing();
  await openList(fake, "twigo://prod-eu/list/apps/v1/deployments");
  const row = screen.getAllByRole("row")[1];
  fireEvent.click(row ?? document.body);
  await settle(4);
  const restart = within(
    screen.getByRole("toolbar", { name: "Deployment actions" }),
  ).getByRole("button", { name: "Restart" });
  expect(restart.getAttribute("aria-disabled")).toBeNull();
  act(() => {
    restart.focus();
  });
  expect(screen.getByRole("tooltip").textContent).toContain(
    "prod-eu is read-only",
  );
  fireEvent.click(restart);
  await settle(4);
  expect(fake.requests("command_plan")).toEqual([
    expect.objectContaining({ action: "restart", space: "prod-eu" }),
  ]);
  expect(fake.streams("command_execute")).toEqual([]);
  const [message, options] =
    error.mock.calls[error.mock.calls.length - 1] ?? [];
  expect(toastWords(message)).toMatch(/^prod-eu is read-only/);
  expect(options?.action?.label).toBe("Unlock for 15 minutes");
});

function twoOfANamespace(): [HTMLElement, HTMLElement] {
  const rows = screen.getAllByRole("row").slice(1);
  const namespaceOf = (row: HTMLElement) =>
    row.querySelector('[data-column="Namespace"]')?.textContent;
  for (const row of rows) {
    const other = rows.find(
      (candidate) =>
        candidate !== row && namespaceOf(candidate) === namespaceOf(row),
    );
    if (other) return [row, other];
  }
  throw new Error("no two rows of one namespace");
}

test("a hovered row asks RBAC for itself: its refused verb draws enabled until the answer, then disabled with the reason, does not run, and draws no row of its namespace disabled", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/apps/v1/deployments");
  const held: (() => void)[] = [];
  const asked: AccessQuery[] = [];
  reviews(fake, (query) => {
    asked.push(query);
    return new Promise<boolean[]>((resolve) => {
      held.push(() => {
        resolve(query.checks.map((check) => check.verb !== "patch"));
      });
    });
  });
  const [first, second] = twoOfANamespace();
  const nameOf = (row: HTMLElement) =>
    row.querySelector('[data-column="Name"]')?.textContent;
  const restart = (row: HTMLElement) =>
    within(row).getByRole("button", { name: "Restart" });

  fireEvent.pointerEnter(first);
  await settle(2);
  expect(hoverIcons(first)).toEqual(["Logs", "Restart"]);
  expect(restart(first).getAttribute("aria-disabled")).toBeNull();
  expect(asked[asked.length - 1]?.checks).toContainEqual(
    expect.objectContaining({ verb: "patch", name: nameOf(first) }),
  );
  for (const answer of held.splice(0)) answer();
  await settle(1);
  expect(restart(first).getAttribute("aria-disabled")).toBe("true");
  act(() => {
    restart(first).focus();
  });
  expect(screen.getByRole("tooltip").textContent).toContain(
    "You may not restart it",
  );
  fireEvent.click(restart(first));
  await settle(4);
  expect(fake.requests("command_plan")).toEqual([]);

  fireEvent.pointerLeave(first);
  fireEvent.pointerEnter(second);
  await settle(2);
  expect(held).toHaveLength(1);
  expect(restart(second).getAttribute("aria-disabled")).toBeNull();
});

test("a hovered row's refused verb is enabled again once the review asked again fails, as the details' is", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/apps/v1/deployments");
  reviews(fake, (query) => query.checks.map((check) => check.verb !== "patch"));
  const row = screen.getAllByRole("row")[3];
  if (!row) throw new Error("a list of deployments");
  const restart = () => within(row).getByRole("button", { name: "Restart" });
  fireEvent.pointerEnter(row);
  await settle(2);
  expect(restart().getAttribute("aria-disabled")).toBe("true");
  fake.reject("access_review", new Error("no answer"));
  await act(() => vi.advanceTimersByTimeAsync(REFUSED_MS));
  await settle(1);
  expect(restart().getAttribute("aria-disabled")).toBeNull();
});

test("a hovered row's verb that another resource as a whole refuses is enabled again once the review asked again fails, as the details' is", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/batch/v1/cronjobs");
  reviews(fake, (query) =>
    query.checks.map((check) => check.resource !== "jobs"),
  );
  const [first] = twoOfANamespace();
  const trigger = () => within(first).getByRole("button", { name: "Trigger" });
  fireEvent.pointerEnter(first);
  await settle(2);
  expect(trigger().getAttribute("aria-disabled")).toBe("true");
  fake.reject("access_review", new Error("no answer"));
  await act(() => vi.advanceTimersByTimeAsync(REFUSED_MS));
  await settle(1);
  expect(trigger().getAttribute("aria-disabled")).toBeNull();
  fireEvent.click(first);
  await settle(4);
  const details = screen.getByRole("complementary", { name: /details/ });
  expect(
    within(details)
      .getByRole("button", { name: "Trigger" })
      .getAttribute("aria-disabled"),
  ).toBeNull();
});

test("a hovered row's verb that another resource as a whole refuses draws disabled at once on a row of the same namespace", async () => {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/batch/v1/cronjobs");
  const held: (() => void)[] = [];
  reviews(
    fake,
    (query) =>
      new Promise((resolve) => {
        held.push(() => {
          resolve(query.checks.map((check) => check.resource !== "jobs"));
        });
      }),
  );
  const [first, second] = twoOfANamespace();
  const trigger = (row: HTMLElement) =>
    within(row).getByRole("button", { name: "Trigger" });

  fireEvent.pointerEnter(first);
  await settle(2);
  expect(trigger(first).getAttribute("aria-disabled")).toBeNull();
  for (const answer of held.splice(0)) answer();
  await settle(1);
  expect(trigger(first).getAttribute("aria-disabled")).toBe("true");

  fireEvent.pointerLeave(first);
  fireEvent.pointerEnter(second);
  await settle(2);
  expect(held).toHaveLength(1);
  expect(trigger(second).getAttribute("aria-disabled")).toBe("true");
  act(() => {
    trigger(second).focus();
  });
  expect(screen.getByRole("tooltip").textContent).toContain(
    "You may not create Jobs here",
  );
});

async function askedDeployments() {
  const fake = cluster();
  await openInStaging(fake, "twigo://staging/list/apps/v1/deployments");
  const asked: AccessQuery[] = [];
  reviews(fake, (query) => {
    asked.push(query);
    return query.checks.map((check) => check.verb !== "patch");
  });
  const rows = () => screen.getAllByRole("row").slice(1);
  const named = (row: HTMLElement) => {
    const name = row.querySelector('[data-column="Name"]')?.textContent;
    return asked.filter((query) =>
      query.checks.some((check) => check.name === name),
    ).length;
  };
  return { asked, rows, named };
}

test("a hovered row is asked about while its icons show, and again once a refusal's hold ends", async () => {
  const { rows, named } = await askedDeployments();
  const hovered = rows()[2];
  if (!hovered) throw new Error("a list of deployments");
  fireEvent.pointerEnter(hovered);
  await settle(2);
  expect(hoverIcons(hovered).length).toBeGreaterThan(0);
  expect(named(hovered)).toBe(1);
  await act(() => vi.advanceTimersByTimeAsync(REFUSED_MS));
  expect(named(hovered)).toBe(2);
});

test("a row the pointer has left is asked about no more", async () => {
  const { rows, named } = await askedDeployments();
  const hovered = rows()[2];
  if (!hovered) throw new Error("a list of deployments");
  fireEvent.pointerEnter(hovered);
  await settle(2);
  expect(named(hovered)).toBe(1);
  fireEvent.pointerLeave(hovered);
  await act(() => vi.advanceTimersByTimeAsync(REFUSED_MS * 2));
  expect(named(hovered)).toBe(1);
});

test("a hovered row is never asked about where the list leaves its icons no room, as beside docked details", async () => {
  const { asked, rows } = await askedDeployments();
  fireEvent.click(rows()[0] ?? document.body);
  await settle(8);
  expect(
    screen.getByRole("complementary", { name: "Deployment details" }).className,
  ).not.toContain("absolute");
  const list = screen.getByRole("grid", { name: "Deployments" });
  screenSize.resize(list, 330);
  await settle(2);
  expect(
    within(list)
      .getAllByRole("columnheader")
      .map((header) => header.textContent),
  ).toEqual(["", "Name", "Pods", "", ""]);
  const before = asked.length;
  for (const row of rows().slice(1, 9)) {
    fireEvent.pointerEnter(row);
    await settle(2);
    expect(hoverIcons(row)).toEqual([]);
    fireEvent.pointerLeave(row);
  }
  expect(asked.length).toBe(before);
});

test("a hovered row's verb the context's mode holds runs on that row and meets the gate's refusal, which offers the unlock", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = refusing();
  await openList(fake, "twigo://prod-eu/list/apps/v1/deployments");
  const row = screen.getAllByRole("row")[3];
  if (!row) throw new Error("a list of deployments");
  const name = row.querySelector('[data-column="Name"]')?.textContent;
  fireEvent.pointerEnter(row);
  await settle(2);
  const restart = within(row).getByRole("button", { name: "Restart" });
  expect(restart.getAttribute("aria-disabled")).toBeNull();
  fireEvent.click(restart);
  await settle(4);
  const plans = fake.requests("command_plan");
  expect(plans).toHaveLength(1);
  expect(plans[0]).toMatchObject({
    action: "restart",
    space: "prod-eu",
    target: { name },
  });
  expect(fake.streams("command_execute")).toEqual([]);
  const [message, options] =
    error.mock.calls[error.mock.calls.length - 1] ?? [];
  expect(toastWords(message)).toMatch(/^prod-eu is read-only/);
  expect(options?.action?.label).toBe("Unlock for 15 minutes");
});

test("a press that moves no focus, on a hover icon, in the details or on the marked rows' bar of the list beside the active one, acts on that list's rows", async () => {
  const active = "twigo://staging/list/apps/v1/deployments";
  const fake = cluster();
  fake.action(
    plan({
      context: { name: "staging", environment: "staging", mode: "guarded" },
      friction: { kind: "typed", text: "staging" },
    }),
  );
  const workbench = await openInStaging(fake, active);
  act(() => {
    workbench.editors.open(`${active}?q=auth`, { side: true });
  });
  await settle(30);
  const [left, right] = screen.getAllByRole("grid");
  if (!left || !right) throw new Error("two lists side by side");
  const rowsOf = (grid: HTMLElement) =>
    within(grid).getAllByRole("row").slice(1);
  const nameOf = (row: HTMLElement | undefined) =>
    row?.querySelector('[data-column="Name"]')?.textContent;
  const selected = rowsOf(left)[0];
  const hovered = rowsOf(right)[1];
  if (!selected || !hovered) throw new Error("rows in both lists");
  expect(nameOf(hovered)).not.toBe(nameOf(selected));
  fireEvent.click(selected);
  await settle(4);
  const planned = () =>
    fake.requests("command_plan").map((request) => {
      const { target, targets } = request as {
        target?: ResourceRef;
        targets?: ResourceRef[];
      };
      return target?.name ?? targets?.map(({ name }) => name).join();
    });
  const press = (element: HTMLElement, name: string | RegExp) => {
    act(() => {
      workbench.editors.activate(active);
    });
    expect(workbench.editors.active).toBe(active);
    fireEvent.click(within(element).getByRole("button", { name }));
  };
  const restartIn = (element: HTMLElement) => {
    press(element, "Restart");
  };

  fireEvent.pointerEnter(hovered);
  await settle(2);
  restartIn(hovered);
  await settle(4);
  expect(planned()).toEqual([nameOf(hovered)]);
  fireEvent.click(screen.getByRole("button", { name: /^Cancel/ }));
  await settle(2);

  fireEvent.click(hovered);
  await settle(4);
  const details = screen
    .getAllByRole("complementary", { name: "Deployment details" })
    .find((aside) => aside.parentElement?.contains(right));
  if (!details) throw new Error("the details of the list on the right");
  restartIn(details);
  await settle(4);
  expect(planned()).toEqual([nameOf(hovered), nameOf(hovered)]);
  fireEvent.click(screen.getByRole("button", { name: /^Cancel/ }));
  await settle(2);

  fireEvent.click(within(hovered).getByRole("checkbox", { name: "Mark row" }));
  await settle(2);
  const bar = screen
    .getAllByRole("toolbar")
    .find(
      (toolbar) =>
        toolbar.textContent.startsWith("1 marked") &&
        toolbar.parentElement?.parentElement?.contains(right),
    );
  if (!bar) throw new Error("the marked rows' bar of the list on the right");
  press(bar, /^Delete/);
  await settle(4);
  expect(planned()).toEqual([
    nameOf(hovered),
    nameOf(hovered),
    nameOf(hovered),
  ]);
});

test("a resource command whose lookup names no list acts on nothing, though a list with a selected row is active", async () => {
  const uri = "twigo://staging/list/apps/v1/deployments";
  const fake = cluster();
  const workbench = await openInStaging(fake, uri);
  const grid = screen.getByRole("grid");
  const row = within(grid).getAllByRole("row")[1];
  if (!row) throw new Error("a list of deployments");
  fireEvent.click(row);
  await settle(4);
  expect(workbench.editors.active).toBe(uri);
  const inList = workbench.keys.lookup(grid);
  const nowhere: Lookup = (key) => (key === LIST_URI ? undefined : inList(key));
  expect(workbench.commands.enabled("k8s.resource.restart", nowhere)).toBe(
    true,
  );
  act(() => {
    void workbench.commands.execute("k8s.resource.restart", nowhere);
  });
  await settle(4);
  expect(fake.requests("command_plan")).toEqual([]);
});
