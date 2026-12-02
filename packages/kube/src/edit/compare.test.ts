import { expect, test } from "vitest";
import type { Backend } from "@twigo/protocol";
import { createMockBackend } from "@twigo/protocol/testing";
import type { Picked } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/testing";
import { comparisons } from "./compare";

const URI = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";

const rows = (picked: Picked) => ("items" in picked ? picked.items : picked);

test("what is typed reaches Rust as the list's text, so an object past the first rows is found by its name", async () => {
  const real = createMockBackend("ready");
  const texts: unknown[] = [];
  const backend: Backend = {
    invoke: (command, request) => {
      if (command === "list_query") {
        texts.push((request as { query: { text: unknown } }).query.text);
      }
      return real.invoke(command, request);
    },
    subscribe: (command, request, onMessage) =>
      real.subscribe(command, request, onMessage),
  };
  const workbench = await testWorkbench("ready", backend);
  const source = comparisons(workbench, URI, true);

  const first = rows(await source(""));
  expect(first).toHaveLength(29);
  expect(first.map(({ id }) => id)).not.toContain(URI);
  expect(first.some(({ description }) => description === "payments")).toBe(
    false,
  );

  const payments = rows(await source("  payments "));
  expect(texts).toEqual([null, "payments"]);
  expect(payments.length).toBeGreaterThan(0);
  expect(payments.every(({ id }) => id.includes("/payments/"))).toBe(true);
  expect(payments[0]?.matches).toEqual([{ start: 0, end: 8 }]);
});

test("what is typed matches names alone, so a 1 is not every pod that is 1/1 ready", async () => {
  const workbench = await testWorkbench("ready");
  const found = rows(await comparisons(workbench, URI, true)("1"));
  expect(found.length).toBeGreaterThan(0);
  expect(found.every(({ label }) => label.includes("1"))).toBe(true);
});

const POD = "twigo://prod-eu/object//v1/pods/default/source";

test("forbidden cluster-wide falls back to the selected namespaces and the object's own, and the picker says so", async () => {
  const workbench = await testWorkbench("rbacTypedNamespaces");
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = await comparisons(workbench, POD, true)("");
  expect(found).toMatchObject({
    notice:
      "You may not list pods in this cluster: these are from the object's own namespace.",
  });
  const items = rows(found);
  expect(items.length).toBeGreaterThan(0);
  expect(items.every(({ id }) => id.includes("/default/"))).toBe(true);
});

test.each([
  [["default", "auth"], "auth"],
  [["auth", "checkout"], "auth, checkout"],
])(
  "namespaces selected that may not be listed (%j) are named, and the rows of the object's own are offered",
  async (namespaces, named) => {
    const workbench = await testWorkbench("rbacTypedNamespaces");
    workbench.spaces.update("prod-eu", (state) => ({ ...state, namespaces }));
    const found = await comparisons(workbench, POD, true)("");
    expect(found).toMatchObject({
      notice: `You may not list pods in this cluster, nor in ${named}: these are from the object's own namespace.`,
    });
    const items = rows(found);
    expect(items.length).toBeGreaterThan(0);
    expect(items.every(({ id }) => id.includes("/default/"))).toBe(true);
  },
);

test("when the object's own namespace is the one refused, the rows are from the other namespaces selected", async () => {
  const workbench = await testWorkbench("rbacTypedNamespaces");
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = await comparisons(
    workbench,
    "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk",
    true,
  )("");
  expect(found).toMatchObject({
    notice:
      "You may not list pods in this cluster, nor in auth: these are from the other namespaces selected.",
  });
  const items = rows(found);
  expect(items.length).toBeGreaterThan(0);
  expect(items.every(({ id }) => id.includes("/default/"))).toBe(true);
});

test("forbidden in the selected namespaces and the object's own says that, not nothing", async () => {
  const workbench = await testWorkbench("rbacTypedNamespaces");
  const auth = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";
  await expect(comparisons(workbench, auth, true)("")).rejects.toThrow(
    "You may not list pods in this cluster, nor in the object's own namespace (auth).",
  );
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["checkout"],
  }));
  await expect(comparisons(workbench, auth, true)("")).rejects.toThrow(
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
  const real = createMockBackend("ready");
  const asked: unknown[] = [];
  const backend: Backend = {
    invoke: (command, request) => {
      if (command === "list_query") {
        asked.push(
          (request as { query: { namespaces: unknown } }).query.namespaces,
        );
      }
      return real.invoke(command, request);
    },
    subscribe: (command, request, onMessage) =>
      real.subscribe(command, request, onMessage),
  };
  const workbench = await testWorkbench("ready", backend);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  const found = rows(await comparisons(workbench, URI, true)("payments"));
  expect(asked).toEqual([[]]);
  expect(found.length).toBeGreaterThan(0);
  expect(found.every(({ id }) => id.includes("/payments/"))).toBe(true);
});
