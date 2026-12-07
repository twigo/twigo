import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError, type History, type Revision } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import type { Lookup } from "@twigo/workbench";
import { serving } from "../../test/cluster";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { diffUri } from "../uri";

withScreenSize(1400);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-07T10:00:00Z"));
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const EDITOR = "twigo://prod-eu/object/apps/v1/deployments/payments/ticker";
const SUBJECT = {
  space: "prod-eu",
  gvr: { group: "apps", version: "v1", resource: "deployments" },
  kind: "Deployment",
  namespaced: true,
  namespace: "payments",
  name: "ticker",
};

const WORKLOAD: Lookup = (key) =>
  ({
    "resource.selected": true,
    "resource.group": "apps",
    "resource.kind": "Deployment",
    "resource.capability.patch": true,
  })[key];

function revision(
  name: string,
  number: number,
  rest: Partial<Revision> = {},
): Revision {
  return {
    name,
    uid: name,
    number,
    earlier: [],
    created: "2026-12-07T09:30:00Z",
    images: [`registry.example/ticker:1.${String(number)}`],
    restart: false,
    cause: null,
    current: false,
    pods: null,
    ...rest,
  };
}

const HISTORY: History = {
  revisions: [
    revision("ticker-4", 4, { current: true }),
    revision("ticker-3", 3, { cause: "bump to 1.3" }),
    revision("ticker-2", 2, { restart: true }),
    revision("ticker-1", 1),
  ],
  problem: null,
};

async function rolling(history: History) {
  const fake = serving(createFake());
  fake.reply("revisions_get", history);
  const workbench = await openList(
    fake,
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  const run = () =>
    workbench.commands.execute("k8s.resource.rollBack", WORKLOAD, SUBJECT);
  return { fake, workbench, run };
}

test("Roll Back… lists the revisions newest first with the current one disabled and the cursor on the previous, and opens the rollback tab of the one chosen", async () => {
  const { fake, workbench, run } = await rolling(HISTORY);
  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  void run();
  await settle(3);

  expect(fake.requests("revisions_get")).toEqual([
    {
      space: "prod-eu",
      target: {
        gvr: SUBJECT.gvr,
        namespaced: true,
        namespace: "payments",
        name: "ticker",
      },
    },
  ]);
  const asking = workbench.quickAccess.session?.pick;
  expect(asking?.placeholder).toBe("Roll back deployment ticker to revision");
  expect(
    asking?.items.map(({ id, label, description, disabled, state }) => [
      id,
      label,
      description,
      disabled,
      state?.label,
    ]),
  ).toEqual([
    ["ticker-4", "4  registry.example/ticker:1.4", "30m", true, "Current"],
    [
      "ticker-3",
      "3  registry.example/ticker:1.3",
      "bump to 1.3 · 30m",
      undefined,
      undefined,
    ],
    ["ticker-2", "2  Restart", "30m", undefined, undefined],
    ["ticker-1", "1  registry.example/ticker:1.1", "30m", undefined, undefined],
  ]);
  expect(asking?.cursor).toBe("ticker-3");

  act(() => {
    asking?.resolve(asking.items.find(({ id }) => id === "ticker-2"));
  });
  await settle(3);
  expect(opened).toHaveBeenCalledWith(
    diffUri({ kind: "rollback", editor: EDITOR, revision: "ticker-2" }),
  );
});

test("the cursor is on the second highest number, whatever order the revisions come in", async () => {
  const { workbench, run } = await rolling({
    revisions: [
      revision("ticker-1", 1),
      revision("ticker-4", 4, { current: true }),
      revision("ticker-2", 2),
    ],
    problem: null,
  });
  void run();
  await settle(3);
  expect(workbench.quickAccess.session?.pick?.cursor).toBe("ticker-2");
});

test("dismissing the pick opens nothing", async () => {
  const { workbench, run } = await rolling(HISTORY);
  const opened = vi.spyOn(workbench.editors, "open");
  void run();
  await settle(3);
  act(() => {
    workbench.quickAccess.session?.pick?.resolve(undefined);
  });
  await settle(3);
  expect(opened).not.toHaveBeenCalledWith(
    expect.stringContaining("/diff/rollback"),
  );
});

test("a workload with only the revision it runs says so and asks nothing", async () => {
  const { workbench, run } = await rolling({
    revisions: [revision("ticker-1", 1, { current: true })],
    problem: null,
  });
  void run();
  await settle(3);
  expect(workbench.quickAccess.session).toBeUndefined();
  expect(
    screen.getByText("deployment ticker has no other revision to roll back to"),
  ).toBeDefined();
});

test("revisions the cluster refuses are reported, and nothing is asked", async () => {
  const { workbench, run } = await rolling({
    revisions: [],
    problem: new IpcError("server.forbidden", "replicasets is forbidden"),
  });
  const report = vi
    .spyOn(workbench, "report")
    .mockImplementation(() => undefined);
  void run();
  await settle(3);
  expect(workbench.quickAccess.session).toBeUndefined();
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({ code: "server.forbidden" }),
    "k8s.resource.rollBack",
  );
});

test("Roll Back… is offered for a Deployment, a StatefulSet and a DaemonSet and no other kind, and says why where RBAC refuses the patch", async () => {
  const workbench = await openList(
    serving(createFake()),
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  const [first] = screen.getAllByRole("row").slice(1);
  if (!first) throw new Error("no rows");
  fireEvent.contextMenu(first);
  await settle(2);
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toContain("Roll Back…");
  fireEvent.keyDown(document.activeElement ?? document.body, {
    key: "Escape",
  });
  await settle(2);

  const kinds = ["Deployment", "StatefulSet", "DaemonSet", "Pod", "Job"];
  const enabled = (kind: string, group: string) => {
    const lookup = (key: string) =>
      ({
        "resource.group": group,
        "resource.kind": kind,
        "resource.selected": true,
        "resource.capability.patch": true,
      })[key];
    return workbench.commands.enabled("k8s.resource.rollBack", lookup);
  };
  expect(
    kinds.map((kind) => [kind, enabled(kind, kind === "Pod" ? "" : "apps")]),
  ).toEqual([
    ["Deployment", true],
    ["StatefulSet", true],
    ["DaemonSet", true],
    ["Pod", false],
    ["Job", false],
  ]);
});

test("without the permission to patch, Roll Back… is there and says what is missing", async () => {
  const { workbench } = await rolling(HISTORY);
  const forbidden: Lookup = (key) =>
    key === "resource.capability.patch" ? false : WORKLOAD(key);
  expect(workbench.commands.enabled("k8s.resource.rollBack", forbidden)).toBe(
    false,
  );
  expect(workbench.commands.reason("k8s.resource.rollBack", forbidden)).toBe(
    "You may not roll it back",
  );
});
