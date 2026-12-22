import { act, cleanup, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, RESOURCES } from "@twigo/protocol/testing";
import { tabsIn } from "@twigo/workbench/testing";
import { serving } from "../test/cluster";
import { openList } from "../test/fake";
import { settle } from "../test/workbench";
import type { Discovery } from "./discovery";
import { listScope } from "./editorScope";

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

test("a list whose URI names namespaces says them as its own", () => {
  expect(listScope(ready, list("v1/pods?ns=auth,payments"))).toEqual([
    "auth",
    "payments",
  ]);
});

test("a list of a kind with no namespaces, or of one that discovery has not answered for, says nothing of its own", () => {
  expect(listScope(ready, list("v1/nodes?ns=payments"))).toBeUndefined();
  const pending = { last: () => undefined };
  expect(listScope(pending, list("v1/pods?ns=payments"))).toBeUndefined();
});

test("the Helm releases are a list of a kind that has namespaces, whatever discovery says", () => {
  const pending = { last: () => undefined };
  expect(
    listScope(pending, new URL("twigo://prod-eu/helm-list?ns=payments")),
  ).toEqual(["payments"]);
});

const HOME = "twigo://prod-eu/home";
const OWN = "twigo://prod-eu/list/v1/pods?ns=payments";
const tab = () =>
  document.querySelector("[role=tab][data-tab-panel-id]:not(:first-child)");

test("a list with a scope of its own says it in its tab, whatever the space's scope is, and one of a kind with no namespaces has none to say", async () => {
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
  cleanup();

  await openList(
    serving(createFake()),
    "twigo://prod-eu/list/v1/nodes?ns=payments",
  );
  await settle(1);
  expect(tab()?.textContent).toBe("Nodes");
});

test("a list that follows the space keeps its title, whatever the space's scope is", async () => {
  const workbench = await openList(serving(createFake()));
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth"],
    }));
  });
  await settle(1);
  expect(tab()?.textContent).toBe("Pods");
});
