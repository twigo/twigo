import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, RESOURCES } from "@twigo/protocol/testing";
import { tabsIn } from "@twigo/workbench/testing";
import { serving } from "../test/cluster";
import { openList } from "../test/fake";
import { settle } from "../test/workbench";
import type { Discovery } from "./discovery";
import { listScope, objectScope } from "./editorScope";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const ready: Pick<Discovery, "last"> = {
  last: () => ({ state: "ready", value: RESOURCES }),
};

const list = (rest: string) => new URL(`twigo://prod-eu/list/${rest}`);

test("a list that follows the space's scope says nothing of its own", () => {
  expect(listScope(ready, list("v1/pods"))).toBeUndefined();
});

test("a list whose URI names namespaces says them as its own, in the words that the list's own scope was always given", () => {
  expect(listScope(ready, list("v1/pods?ns=auth,payments"))).toEqual({
    namespaces: ["auth", "payments"],
    own: true,
    tooltip: "This list shows auth, payments whatever the cluster's scope is",
  });
});

test("a list of a kind with no namespaces, or of one that discovery has not answered for, says nothing of its own", () => {
  expect(listScope(ready, list("v1/nodes?ns=payments"))).toBeUndefined();
  const pending = { last: () => undefined };
  expect(listScope(pending, list("v1/pods?ns=payments"))).toBeUndefined();
});

test("the Helm releases are a list of a kind that has namespaces, whatever discovery says", () => {
  const pending = { last: () => undefined };
  expect(
    listScope(pending, new URL("twigo://prod-eu/helm-list?ns=payments"))
      ?.namespaces,
  ).toEqual(["payments"]);
});

test("an object in a namespace says it, and says it is where the object is, not the page's own choice", () => {
  expect(
    objectScope(
      new URL(
        "twigo://prod-eu/object/apps/v1/deployments/payments/checkout-api",
      ),
    ),
  ).toEqual({
    namespaces: ["payments"],
    own: false,
    tooltip: "checkout-api is in payments",
  });
});

test("a cluster-scoped object leaves the space's scope as it is", () => {
  expect(
    objectScope(new URL("twigo://prod-eu/object/v1/nodes/node-1")),
  ).toBeUndefined();
});

const HOME = "twigo://prod-eu/home";
const OWN = "twigo://prod-eu/list/v1/pods?ns=payments";
const tab = () =>
  document.querySelector("[role=tab][data-tab-panel-id]:not(:first-child)");

test("a list with a scope of its own says it in its tab and in the title bar, which says what the space's scope would not", async () => {
  const workbench = await openList(serving(createFake()), OWN);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth"],
    }));
  });
  await settle(1);
  expect(tabsIn("editor")).toEqual([HOME, OWN]);
  expect(tab()?.textContent).toBe("Pods · payments");
  expect(screen.getByRole("tab", { name: "Pods · payments" })).toBe(tab());
  const fact = screen.getByRole("group", {
    name: "This list shows payments whatever the cluster's scope is",
  });
  expect(fact.textContent).toBe("payments");
  expect(fact.querySelector("svg")).not.toBeNull();
  expect(
    screen.queryByRole("button", { name: /^Select namespace/ }),
  ).toBeNull();

  fireEvent.click(fact);
  expect(workbench.quickAccess.session).toBeUndefined();
  expect(workbench.spaces.state("prod-eu").namespaces).toEqual(["auth"]);
});

test("a list that follows the space keeps its title, and the title bar names the space's scope and opens its picker", async () => {
  const fake = serving(createFake());
  fake.reply("namespaces_list", ["auth", "default", "payments"]);
  const workbench = await openList(fake);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth"],
    }));
  });
  await settle(1);
  expect(tab()?.textContent).toBe("Pods");
  fireEvent.click(
    screen.getByRole("button", { name: "Select namespace, auth" }),
  );
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});

test("a list of a kind with no namespaces opened with some shows the space's scope and no scope in its title", async () => {
  await openList(
    serving(createFake()),
    "twigo://prod-eu/list/v1/nodes?ns=payments",
  );
  await settle(1);
  expect(tab()?.textContent).toBe("Nodes");
  expect(
    screen.getByRole("button", { name: "Select namespace, All namespaces" }),
  ).toBeTruthy();
});
