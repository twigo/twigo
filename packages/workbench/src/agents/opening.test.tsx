import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { toIpcError } from "@twigo/protocol";
import { createFake, space } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import { nameOf, tabsIn } from "../testing";
import { WorkbenchView } from "../WorkbenchView";

afterEach(cleanup);

async function mounted() {
  const fake = threeSpaces(createFake());
  const workbench = await testWorkbench(fake);
  workbench.editors.register({
    id: "test.note",
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  await act(() => workbench.agents.watch());
  render(<WorkbenchView workbench={workbench} />);
  const open = (id: string, address: string) => {
    act(() => {
      fake.stream("agents_watch").push({
        event: "open",
        space: space(id),
        address,
      });
    });
  };
  return { workbench, open };
}

test("an agent's open goes to the address's space and shows its editor there", async () => {
  const { workbench, open } = await mounted();
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  open("dev", "twigo://dev/note/web");
  expect(workbench.spaces.active?.id).toBe("dev");
  await screen.findByText("body of twigo://dev/note/web");
  expect(tabsIn("editor")).toEqual(["twigo://dev/note/web"]);
});

test("a space the window does not list yet is added, and the open goes to it", async () => {
  const { workbench, open } = await mounted();
  expect(workbench.spaces.get("qa")).toBeUndefined();
  open("qa", "twigo://qa/note/api");
  expect(workbench.spaces.get("qa")?.id).toBe("qa");
  expect(workbench.spaces.active?.id).toBe("qa");
  await screen.findByText("body of twigo://qa/note/api");
});

test("each open lets the window's host know, and an address no editor opens is reported and does not", async () => {
  const { workbench, open } = await mounted();
  const opened = vi.fn();
  workbench.agents.opened.subscribe(opened);
  const report = vi.spyOn(workbench, "report");
  open("dev", "twigo://dev/note/web");
  expect(opened).toHaveBeenCalledTimes(1);
  open("staging", "twigo://staging/unknown/x");
  expect(opened).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenCalledTimes(1);
});

test("an open of a space whose context the catalog lacks moves nothing, tells the host nothing and is reported as an unlisted context", async () => {
  const { workbench, open } = await mounted();
  const opened = vi.fn();
  workbench.agents.opened.subscribe(opened);
  const report = vi.spyOn(workbench, "report");
  open("ghost", "twigo://ghost/note/web");
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.spaces.get("ghost")).toBeUndefined();
  expect(tabsIn("editor")).toEqual([]);
  expect(opened).not.toHaveBeenCalled();
  expect(report).toHaveBeenCalledTimes(1);
  expect(toIpcError(report.mock.calls[0]?.[0]).code).toBe("context.not-listed");
});

test("an agent's open leaves the focus where the person's keys are, whatever the open puts on screen", async () => {
  const { open } = await mounted();
  const outside = document.createElement("button");
  document.body.append(outside);
  outside.focus();
  open("dev", "twigo://dev/note/web");
  await screen.findByText("body of twigo://dev/note/web");
  expect(document.activeElement).toBe(outside);
  open("dev", "twigo://dev/note/api");
  await screen.findByText("body of twigo://dev/note/api");
  expect(document.activeElement).toBe(outside);
  outside.remove();
});
