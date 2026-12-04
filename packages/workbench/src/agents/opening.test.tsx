import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { toIpcError } from "@twigo/protocol";
import { createFake, space } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import type { Workbench } from "../services";
import { nameOf, tabsIn } from "../testing";
import { WorkbenchView } from "../WorkbenchView";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function mounted() {
  const fake = threeSpaces(createFake());
  const workbench = await testWorkbench(fake);
  workbench.editors.register({
    id: "test.note",
    kind: "note",
    title: nameOf,
    component: ({ uri }) => (
      <button type="button" data-note={uri}>
        body of {uri}
      </button>
    ),
    focus: (uri) => {
      document.querySelector<HTMLElement>(`[data-note="${uri}"]`)?.focus();
    },
  });
  workbench.editors.register({
    id: "test.session",
    kind: "session",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <p>session {uri}</p>,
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

async function keysIn(workbench: Workbench, uri: string, preview = false) {
  act(() => {
    workbench.editors.open(uri, { preview });
  });
  const body = await screen.findByText(`body of ${uri}`);
  act(() => {
    body.focus();
  });
  expect(document.activeElement).toBe(body);
  return body;
}

const previewOf = (uri: string) =>
  document
    .querySelector(`[data-tab-panel-id="${uri}"] [data-preview]`)
    ?.getAttribute("data-preview");

function elsewhere() {
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
}

test("while the window has the focus, an open in the active space adds a tab behind the person's and moves neither it nor the keys", async () => {
  const { workbench, open } = await mounted();
  const mine = await keysIn(workbench, "twigo://prod-eu/note/mine", true);
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/note/mine",
    "twigo://prod-eu/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
  expect(previewOf("twigo://prod-eu/note/mine")).toBe("true");
  expect(document.activeElement).toBe(mine);
  expect(mine.isConnected).toBe(true);
  expect(screen.queryByText("body of twigo://prod-eu/note/web")).toBeNull();
});

test("while the window has the focus, an open in another space adds the space to the rail and the tab there, however many spaces show first", async () => {
  const { workbench, open } = await mounted();
  const mine = await keysIn(workbench, "twigo://prod-eu/note/mine");
  open("qa", "twigo://qa/note/api");
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.spaces.get("qa")?.id).toBe("qa");
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
  expect(document.activeElement).toBe(mine);
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    workbench.spaces.select("qa");
  });
  await screen.findByText("body of twigo://qa/note/api");
  expect(tabsIn("editor")).toEqual(["twigo://qa/note/api"]);
});

test("an open in another space joins its active group behind its active tab", async () => {
  const { workbench, open } = await mounted();
  act(() => {
    workbench.spaces.select("dev");
  });
  await keysIn(workbench, "twigo://dev/note/old");
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  open("dev", "twigo://dev/note/web");
  act(() => {
    workbench.spaces.select("dev");
  });
  await screen.findByText("body of twigo://dev/note/old");
  expect(tabsIn("editor")).toEqual([
    "twigo://dev/note/old",
    "twigo://dev/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://dev/note/old");
});

test("where the active space's area holds no tab, the tab waits for the person's next open there and joins it", async () => {
  const { workbench, open } = await mounted();
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(tabsIn("editor")).toEqual([]);
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/note/mine",
    "twigo://prod-eu/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
});

test("a hidden panel takes the tab at once, as nothing the person sees changes", async () => {
  const { workbench, open } = await mounted();
  open("prod-eu", "twigo://prod-eu/session/x");
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
  expect(workbench.spaces.state("prod-eu").parts.panel.visible).toBe(false);
});

test("while another app has the focus, the open goes to its space and shows its editor, and the keys stay where the person left them", async () => {
  const { workbench, open } = await mounted();
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  const outside = document.createElement("button");
  document.body.append(outside);
  outside.focus();
  elsewhere();
  open("dev", "twigo://dev/note/web");
  expect(workbench.spaces.active?.id).toBe("dev");
  await screen.findByText("body of twigo://dev/note/web");
  expect(workbench.editors.active).toBe("twigo://dev/note/web");
  expect(document.activeElement).toBe(outside);
  open("qa", "twigo://qa/note/api");
  expect(workbench.spaces.get("qa")?.id).toBe("qa");
  expect(workbench.spaces.active?.id).toBe("qa");
  await screen.findByText("body of twigo://qa/note/api");
  expect(document.activeElement).toBe(outside);
  outside.remove();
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
  for (const focused of [true, false]) {
    vi.spyOn(document, "hasFocus").mockReturnValue(focused);
    open("ghost", "twigo://ghost/note/web");
  }
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.spaces.get("ghost")).toBeUndefined();
  expect(tabsIn("editor")).toEqual([]);
  expect(opened).not.toHaveBeenCalled();
  expect(report).toHaveBeenCalledTimes(2);
  for (const [error] of report.mock.calls) {
    expect(toIpcError(error).code).toBe("context.not-listed");
  }
});
