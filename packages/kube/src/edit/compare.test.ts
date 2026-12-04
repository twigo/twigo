import { expect, test } from "vitest";
import type { ListedRows, ListQuery, PartState, Row } from "@twigo/protocol";
import {
  createFake,
  podRow,
  POD_COLUMNS,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Picked } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { comparisons } from "./compare";

const URI = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";

const rows = (picked: Picked) => ("items" in picked ? picked.items : picked);

const forbidden = (name: string): PartState => ({
  part: { kind: "namespace", name },
  state: { state: "forbidden", verb: "list", resource: "pods" },
  shown: false,
});

function listed(
  found: readonly Row[],
  refused: readonly string[] = [],
): ListedRows {
  return {
    total: found.length,
    columns: [...POD_COLUMNS],
    rows: [...found],
    counts: null,
    status: { state: "ready" },
    parts: { count: 1, unready: refused.map(forbidden), omitted: 0 },
  };
}

const NOT_LISTED: ListedRows = {
  ...listed([]),
  status: { state: "forbidden", verb: "list", resource: "pods" },
};

const PODS = [
  podRow("auth-api-1a4uyl1-r2bkk", { namespace: "auth" }),
  podRow("auth-api-1a4uyl1-x", { namespace: "auth" }),
  podRow("payments-api-7f9c8d6b5-h8lbx"),
  podRow("payments-worker-5c4d9b7f6-k2m8q"),
];

function asked(fake: FakeBackend): ListQuery[] {
  return fake.requests("list_query").map(({ query }) => query);
}

function answering(
  fake: FakeBackend,
  answers: Readonly<Record<string, ListedRows>>,
) {
  fake.reply("list_query", ({ query }) => {
    const answer = answers[query.namespaces.join(",")];
    if (answer === undefined) {
      throw new Error(`no answer for [${query.namespaces.join(",")}]`);
    }
    return answer;
  });
}

test("what is typed reaches Rust as the list's text, trimmed, and the object itself is left out of what it offers", async () => {
  const fake = createFake();
  fake.reply("list_query", () => listed(PODS));
  const workbench = await testWorkbench(fake);
  const source = comparisons(workbench, URI, true);

  const first = rows(await source(""));
  expect(first.map(({ id }) => id)).not.toContain(URI);
  expect(first).toHaveLength(PODS.length - 1);
  expect(first.map(({ description }) => description)).toEqual([
    "auth",
    "payments",
    "payments",
  ]);

  const payments = rows(await source("  payments "));
  expect(asked(fake).map(({ text }) => text)).toEqual([null, "payments"]);
  expect(payments[1]?.label).toBe("payments-api-7f9c8d6b5-h8lbx");
  expect(payments[1]?.matches).toEqual([{ start: 0, end: 8 }]);
});

test("what is typed matches names alone, so a 1 is not every pod that is 1/1 ready", async () => {
  const fake = createFake();
  fake.reply("list_query", () => listed(PODS));
  const workbench = await testWorkbench(fake);
  await comparisons(workbench, URI, true)("1");
  expect(asked(fake)).toMatchObject([{ text: "1", nameOnly: true }]);
});

const POD = "twigo://prod-eu/object//v1/pods/default/source";

const SOURCE = podRow("source", { namespace: "default" });
const OTHER = podRow("other", { namespace: "default" });

test("forbidden cluster-wide falls back to the selected namespaces and the object's own, and the picker says so", async () => {
  const fake = createFake();
  answering(fake, { "": NOT_LISTED, default: listed([SOURCE, OTHER]) });
  const workbench = await testWorkbench(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = await comparisons(workbench, POD, true)("");
  expect(found).toMatchObject({
    notice:
      "You may not list pods in this cluster: these are from the object's own namespace.",
  });
  expect(rows(found).map(({ label }) => label)).toEqual(["other"]);
  expect(asked(fake).map(({ namespaces }) => namespaces)).toEqual([
    [],
    ["default"],
  ]);
});

test.each([
  [["default", "auth"], "auth"],
  [["auth", "checkout"], "auth, checkout"],
])(
  "namespaces selected that may not be listed (%j) are named, and the rows of the object's own are offered",
  async (namespaces, named) => {
    const fake = createFake();
    const together = [...new Set([...namespaces, "default"])];
    answering(fake, {
      "": NOT_LISTED,
      [together.join(",")]: listed(
        [SOURCE, OTHER],
        namespaces.filter((name) => name !== "default"),
      ),
    });
    const workbench = await testWorkbench(fake);
    workbench.spaces.update("prod-eu", (state) => ({ ...state, namespaces }));
    const found = await comparisons(workbench, POD, true)("");
    expect(found).toMatchObject({
      notice: `You may not list pods in this cluster, nor in ${named}: these are from the object's own namespace.`,
    });
    expect(rows(found).map(({ label }) => label)).toEqual(["other"]);
  },
);

test("when the object's own namespace is the one refused, the rows are from the other namespaces selected", async () => {
  const fake = createFake();
  answering(fake, {
    "": NOT_LISTED,
    "default,auth": listed([SOURCE, OTHER], ["auth"]),
  });
  const workbench = await testWorkbench(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = await comparisons(workbench, URI, true)("");
  expect(found).toMatchObject({
    notice:
      "You may not list pods in this cluster, nor in auth: these are from the other namespaces selected.",
  });
  expect(rows(found).map(({ id }) => id)).toEqual([
    "twigo://prod-eu/object//v1/pods/default/source",
    "twigo://prod-eu/object//v1/pods/default/other",
  ]);
});

test("forbidden in the selected namespaces and the object's own says that, not nothing", async () => {
  const fake = createFake();
  answering(fake, {
    "": NOT_LISTED,
    auth: NOT_LISTED,
    "checkout,auth": NOT_LISTED,
  });
  const workbench = await testWorkbench(fake);
  await expect(comparisons(workbench, URI, true)("")).rejects.toThrow(
    "You may not list pods in this cluster, nor in the object's own namespace (auth).",
  );
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["checkout"],
  }));
  await expect(comparisons(workbench, URI, true)("")).rejects.toThrow(
    "You may not list pods in this cluster, nor in the namespaces selected and the object's own.",
  );
  await expect(
    comparisons(
      workbench,
      "twigo://prod-eu/object//v1/nodes/some-node",
      false,
    )(""),
  ).rejects.toThrow("You may not list nodes in this cluster.");
});

test("it searches every namespace of the kind, not the ones selected for the lists", async () => {
  const fake = createFake();
  fake.reply("list_query", () => listed(PODS.slice(2)));
  const workbench = await testWorkbench(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = rows(await comparisons(workbench, URI, true)("payments"));
  expect(asked(fake).map(({ namespaces }) => namespaces)).toEqual([[]]);
  expect(found.map(({ description }) => description)).toEqual([
    "payments",
    "payments",
  ]);
});
