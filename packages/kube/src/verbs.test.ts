import { Trash2 } from "lucide-react";
import { expect, test } from "vitest";
import {
  listQuery,
  type OperationEvent,
  type ResourceRef,
} from "@twigo/protocol";
import { createFake, type FakeBackend, plan } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { ListStatuses } from "./list/listStatus";
import { Selection } from "./selection";
import { onMarked } from "./verbs";

const GVR = { group: "", version: "v1", resource: "pods" };
const LIST = "twigo://prod-eu/list/v1/pods";
const ROWS = ["shop/web", "blog/web", "shop/api", "blog/api"];

const pod = (row: string): ResourceRef => {
  const [namespace = "", name = ""] = row.split("/");
  return { gvr: GVR, namespaced: true, namespace, name };
};

const ERROR = {
  code: "server.forbidden" as const,
  kind: "forbidden" as const,
  message: "Deleted 1 of 4 pods; pod api: forbidden",
};

async function marksAfter(
  outcome: Parameters<FakeBackend["action"]>[1],
  script?: (fake: FakeBackend) => void,
): Promise<string[]> {
  const fake = createFake();
  fake.action(plan({ friction: { kind: "atOnce" } }), outcome);
  script?.(fake);
  const workbench = await testWorkbench(fake);
  const selection = new Selection();
  const statuses = new ListStatuses();
  statuses.set(LIST, {
    title: "Pods",
    query: listQuery({ space: "prod-eu", gvr: GVR, namespaced: true }),
    total: ROWS.length,
    status: { state: "ready" },
    parts: { count: 1, unready: [], omitted: 0 },
    columns: [],
    counts: [],
    joined: null,
    healthUnread: null,
  });
  selection.mark(LIST, ROWS, true);
  await onMarked(
    selection,
    statuses,
    (key) => (key === "list.uri" ? LIST : undefined),
    (space, targets) =>
      workbench.operations.run(
        { action: "delete", space, targets },
        { icon: Trash2 },
      ),
  );
  expect(fake.requests("command_plan")).toEqual([
    { action: "delete", space: "prod-eu", targets: ROWS.map(pod) },
  ]);
  return [...selection.marks(LIST)];
}

test.each<[string, OperationEvent]>([
  [
    "stopped",
    {
      state: "stopped",
      text: "Stopped",
      done: ["shop/web", "blog/api"].map(pod),
    },
  ],
  [
    "failed",
    { state: "failed", error: ERROR, done: ["shop/web", "blog/api"].map(pod) },
  ],
])(
  "an action that %s takes the marks off what is done, and leaves a row of the same name in another namespace",
  async (_, event) => {
    expect(await marksAfter([event])).toEqual(["blog/web", "shop/api"]);
  },
);

test("an action that is done takes every mark off, and one that did nothing or that the gate refused takes none", async () => {
  expect(
    await marksAfter([
      { state: "done", text: "Deleted 4 pods", undoUntil: null },
    ]),
  ).toEqual([]);
  expect(await marksAfter({ refuse: "bus.not-waiting" })).toEqual(ROWS);
  expect(
    await marksAfter([{ state: "failed", error: ERROR, done: [] }]),
  ).toEqual(ROWS);
  const refused = await marksAfter(undefined, (fake) => {
    fake.refuse("command_plan", "policy.blocked", "prod-eu is read-only", {
      blocked: {
        context: "prod-eu",
        mode: "read-only",
        source: { kind: "environment", environment: "production" },
        class: "write",
        reason: "mode",
        verb: "delete",
        target: "pods in shop",
      },
    });
  });
  expect(refused).toEqual(ROWS);
});
