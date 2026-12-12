import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ApprovalAsk, Opening } from "@twigo/protocol";
import { context, createFake, space } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import type { Workbench } from "@twigo/workbench";
import { tabsIn } from "@twigo/workbench/testing";
import { serving } from "../test/cluster";
import { openList } from "../test/fake";
import { settle } from "../test/workbench";

withScreenSize();

const POD: Opening = {
  kind: "object",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespace: "default",
  name: "web-1",
};

const PODS: Opening = {
  kind: "list",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaces: [],
};

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function keysInPods() {
  const fake = serving(createFake());
  fake.contexts(context("staging"));
  const workbench = await openList(fake);
  await act(() => workbench.agents.watch());
  const grid = screen.getByRole("grid", { name: "Pods" });
  act(() => {
    grid.focus();
  });
  const open = async (id: string, opening: Opening) => {
    act(() => {
      fake.stream("agents_watch").push({
        event: "open",
        space: space(id),
        opening,
        label: "Claude Code",
      });
    });
    await settle(4);
  };
  return { workbench, fake, grid, open };
}

async function keysStayIn(workbench: Workbench, grid: HTMLElement) {
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.editors.active).toBe("twigo://prod-eu/list/v1/pods");
  expect(document.activeElement).toBe(grid);
  const execute = vi.spyOn(workbench.commands, "execute");
  fireEvent.keyDown(document.activeElement ?? document.body, {
    code: "KeyJ",
    key: "j",
  });
  await settle(2);
  expect(execute).toHaveBeenCalledWith(
    "list.focusDown",
    expect.anything(),
    undefined,
  );
  expect(grid.querySelectorAll("[role=row][aria-selected=true]")).toHaveLength(
    1,
  );
}

test("an agent's open of a pod in the space whose list has the keys leaves the list in front with the keys, and the next key moves its row", async () => {
  const { workbench, grid, open } = await keysInPods();
  await open("prod-eu", POD);
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/home",
    "twigo://prod-eu/list/v1/pods",
    "twigo://prod-eu/object//v1/pods/default/web-1",
  ]);
  await keysStayIn(workbench, grid);
});

test("an agent's open of a draft adds its tab and leaves the list in front with the keys, and nothing is previewed until the person comes to it", async () => {
  const { workbench, fake, grid, open } = await keysInPods();
  const id = "0123456789abcdef0123456789abcdef";
  fake.reply("draft_open", {
    space: "prod-eu",
    opened: null,
    edited: {
      apiVersion: "v1",
      kind: "ConfigMap",
      metadata: { name: "settings", namespace: "default" },
    },
    label: "Claude Code",
  });
  fake.reply("schema_get", "{}");
  await open("prod-eu", { kind: "draft", id });
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/home",
    "twigo://prod-eu/list/v1/pods",
    `twigo://prod-eu/draft/${id}`,
  ]);
  await keysStayIn(workbench, grid);
  expect(fake.requests("draft_open")).toEqual([id]);
  expect(fake.requests("apply_preview")).toEqual([]);
});

async function noKeyRuns(workbench: Workbench) {
  expect(document.activeElement).toBe(document.body);
  const execute = vi.spyOn(workbench.commands, "execute");
  for (const [code, key] of [
    ["KeyS", "s"],
    ["KeyJ", "j"],
  ] as const) {
    fireEvent.keyDown(document.body, { code, key });
    await settle(2);
  }
  expect(execute).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(document.body);
}

test("while another app has the focus, an agent's open of a pod in the space whose list has the keys shows the pod and gives it no key: s and j run nothing", async () => {
  const { workbench, grid, open } = await keysInPods();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await open("prod-eu", POD);
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object//v1/pods/default/web-1",
  );
  expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
  expect(grid.isConnected).toBe(false);
  await noKeyRuns(workbench);
});

test("while another app has the focus, an agent's open in another space shows its list and gives it no key: s and j run nothing", async () => {
  const { workbench, grid, open } = await keysInPods();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await open("staging", PODS);
  expect(workbench.spaces.active?.id).toBe("staging");
  expect(workbench.editors.active).toBe("twigo://staging/list/v1/pods");
  const shown = screen.getByRole("grid", { name: "Pods" });
  expect(shown).not.toBe(grid);
  expect(shown.querySelectorAll("[role=row]").length).toBeGreaterThan(1);
  await noKeyRuns(workbench);
});

const ASK: ApprovalAsk = {
  id: 1,
  context: "staging",
  process: "kubectl",
  command: null,
  verb: "patch",
  class: "write",
  target: "deployments/web in default",
  impersonate: null,
  detail: { kind: "diff", live: {}, result: {}, warnings: [] },
  typed: false,
  lastingMinutes: 15,
  unmarked: false,
};

test.each([
  ["that comes after an agent's open of a pod and is withdrawn", false],
  ["on screen before an agent's open of a pod and withdrawn after it", true],
])(
  "while another app has the focus, an approval ask %s gives the pod no key: s and j run nothing",
  async (_, first) => {
    const { workbench, fake, open } = await keysInPods();
    await act(() => workbench.approvals.watch());
    const raise = async () => {
      act(() => {
        fake.stream("approvals_watch").push({ event: "asked", ask: ASK });
      });
      await settle(2);
      expect(screen.getByRole("dialog")).toBeTruthy();
    };
    if (first) await raise();
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    await open("prod-eu", POD);
    if (!first) await raise();
    act(() => {
      fake.stream("approvals_watch").push({ event: "withdrawn", id: 1 });
    });
    await settle(4);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
    await noKeyRuns(workbench);
  },
);

test("an agent's open in another space leaves the space, the list and the keys as they were, and the next key moves the list's row", async () => {
  const { workbench, grid, open } = await keysInPods();
  await open("staging", PODS);
  await keysStayIn(workbench, grid);
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle();
  expect(tabsIn("editor")).toEqual([
    "twigo://staging/home",
    "twigo://staging/list/v1/pods",
  ]);
});
