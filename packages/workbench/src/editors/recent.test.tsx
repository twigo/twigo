import { act, cleanup, render } from "@testing-library/react";
import { House } from "lucide-react";
import { afterEach, expect, test } from "vitest";
import { createFake, context, type FakeBackend } from "@twigo/protocol/testing";
import { testWorkbench } from "../fake";
import { nameOf } from "../testing";
import { WorkbenchView } from "../WorkbenchView";

afterEach(cleanup);

async function mounted(fake: FakeBackend = createFake()) {
  const workbench = await testWorkbench(fake);
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  const open = (uri: string, options?: { side?: boolean }) => {
    act(() => {
      workbench.editors.open(uri, options);
    });
  };
  const groups = () =>
    [
      ...document.querySelectorAll(
        ".twigo-dockview:not(.twigo-panel) .dv-groupview",
      ),
    ].map((group) =>
      [...group.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
    );
  return { workbench, open, groups };
}

test("an editor opened to the side gets a new group to the right of the active one", async () => {
  const { workbench, open, groups } = await mounted();
  open("twigo://prod-eu/note/a");
  open("twigo://prod-eu/note/b");
  open("twigo://prod-eu/note/c", { side: true });
  expect(groups()).toEqual([["a", "b"], ["c"]]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/c");
  open("twigo://prod-eu/note/a", { side: true });
  expect(groups()).toEqual([["a", "b"], ["c"]]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/a");
});

test("each space keeps the editors it opened, newest first, in its state", async () => {
  const fake = createFake();
  fake.contexts(context("staging"));
  const { workbench, open } = await mounted(fake);
  open("twigo://prod-eu/note/a");
  open("twigo://prod-eu/note/b");
  open("twigo://prod-eu/note/a");
  act(() => {
    workbench.spaces.select("staging");
  });
  open("twigo://staging/note/staged");
  expect(workbench.recent.list("prod-eu")).toEqual([
    { uri: "twigo://prod-eu/note/a", title: "a" },
    { uri: "twigo://prod-eu/note/b", title: "b" },
  ]);
  expect(workbench.recent.list("staging")).toEqual([
    { uri: "twigo://staging/note/staged", title: "staged" },
  ]);
  await workbench.state.settled();
  const stored = fake
    .requests("state_set")
    .flat()
    .filter(({ space, key }) => space === "staging" && key === "recent");
  expect(stored.map(({ value }) => value)).toEqual([
    JSON.stringify({
      version: 1,
      value: [{ uri: "twigo://staging/note/staged", title: "staged" }],
    }),
  ]);
});

test("a recent editor takes the title its editor gives it", async () => {
  const { workbench, open } = await mounted();
  open("twigo://prod-eu/note/pods");
  act(() => {
    workbench.editors.setTitle("twigo://prod-eu/note/pods", "Pods");
  });
  expect(workbench.recent.list("prod-eu")).toEqual([
    { uri: "twigo://prod-eu/note/pods", title: "Pods" },
  ]);
});

test("a space keeps its last twenty editors", async () => {
  const { workbench, open } = await mounted();
  for (let index = 0; index < 25; index++)
    open(`twigo://prod-eu/note/n${String(index)}`);
  const recent = workbench.recent.list("prod-eu");
  expect(recent).toHaveLength(20);
  expect(recent[0]?.uri).toBe("twigo://prod-eu/note/n24");
  expect(recent[19]?.uri).toBe("twigo://prod-eu/note/n5");
});

test("a recent editor whose address does not parse is not listed, and the others are", async () => {
  const { workbench, open } = await mounted();
  open("twigo://prod-eu/note/a");
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      recent: [
        { uri: "k8s://prod-eu//v1/pods/payments/api-0", title: "api-0" },
        ...state.recent,
      ],
    }));
  });
  expect(workbench.recent.list("prod-eu")).toEqual([
    { uri: "twigo://prod-eu/note/a", title: "a" },
  ]);
});

test("a permanent editor is no recent editor, however often it is the active one", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  workbench.editors.register({
    kind: "home",
    title: () => "Home",
    icon: ({ className }) => <House className={className} />,
    permanent: (space) => `twigo://${space}/home`,
    component: () => <p>the home</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  expect(workbench.editors.active).toBe("twigo://prod-eu/home");
  expect(workbench.recent.list("prod-eu")).toEqual([]);

  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  act(() => {
    workbench.editors.activate("twigo://prod-eu/home");
  });
  expect(workbench.editors.active).toBe("twigo://prod-eu/home");
  expect(workbench.recent.list("prod-eu")).toEqual([
    { uri: "twigo://prod-eu/note/a", title: "a" },
  ]);
});
