import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  EmbeddedList as Spec,
  ObjectRef,
  ViewState,
} from "@twigo/protocol";
import {
  createFake,
  firstBatch,
  listBatch,
  POD_COLUMNS,
  row,
  settings,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { EditorShownContext } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { KUBE_KEYS } from "../contextKeys";
import { inWorkbench } from "@twigo/workbench/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { answering, listed, viewing } from "../../test/cluster";
import { settle } from "../../test/workbench";
import { EmbeddedList } from "./EmbeddedList";
import { OverviewStates } from "./overviewStates";

const layout = withScreenSize(1000);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const NODE_PODS: Spec = {
  gvr: { group: "", version: "v1", resource: "pods" },
  kind: "Pod",
  namespaced: true,
  namespace: null,
  fieldSelector: "spec.nodeName=prod-eu-node-0",
  owners: null,
};

const EVENTS: Spec = {
  gvr: { group: "", version: "v1", resource: "events" },
  kind: "Event",
  namespaced: true,
  namespace: "payments",
  fieldSelector: null,
  owners: null,
};

async function shown(
  list: Spec,
  onOpen: (target: ObjectRef) => void,
  states = new OverviewStates(),
  fake: FakeBackend = viewing(createFake()),
  editorShown = true,
) {
  const pending = testWorkbench(fake);
  await vi.advanceTimersByTimeAsync(10);
  const workbench = await pending;
  workbench.keys.registry.register(KUBE_KEYS);
  render(
    <EmbeddedList
      list={list}
      space="prod-eu"
      states={states}
      kind="/nodes"
      id="core.pods"
      onOpen={onOpen}
    />,
    {
      wrapper: ({ children }) => {
        const Workbench = inWorkbench(workbench);
        return (
          <Workbench>
            <EditorShownContext.Provider value={editorShown}>
              {children}
            </EditorShownContext.Provider>
          </Workbench>
        );
      },
    },
  );
  await settle();
  return workbench;
}

function rows(): HTMLElement[] {
  return within(screen.getByRole("grid")).getAllByRole("row").slice(1);
}

test("a node's pods come counted by status, and a row opens its pod", async () => {
  const onOpen = vi.fn();
  await shown(NODE_PODS, onOpen);
  const first = rows()[0];
  expect(first).toBeDefined();
  expect(document.body.textContent).toMatch(/\d+ Running/);
  act(() => {
    first?.click();
  });
  const name = first?.textContent ?? "";
  expect(onOpen).toHaveBeenCalledOnce();
  const target = onOpen.mock.calls[0]?.[0] as ObjectRef;
  expect(target).toMatchObject({ group: "", version: "v1", kind: "Pod" });
  expect(target.namespace).not.toBeNull();
  expect(name).toContain(target.name);
});

test("the line of counts leaves out the rows whose health is not known", async () => {
  await shown(
    {
      ...NODE_PODS,
      gvr: { group: "batch", version: "v1", resource: "jobs" },
      kind: "Job",
      fieldSelector: null,
      owners: ["load-uid"],
    },
    vi.fn(),
    new OverviewStates(),
    answering(createFake(), {
      ...firstBatch(POD_COLUMNS, [row("load", ["load"])]),
      counts: [
        { value: "", count: 1 },
        { value: "failing", count: 2 },
      ],
    }),
  );
  expect(document.querySelector("p")?.textContent).toBe("2 failing");
});

test("the keys of lists move along its rows and open one", async () => {
  const onOpen = vi.fn();
  const workbench = await shown(NODE_PODS, onOpen);
  const grid = screen.getByRole("grid");
  act(() => {
    grid.focus();
  });
  const lookup = workbench.keys.lookup(grid);
  await act(async () => {
    await workbench.commands.execute("list.focusDown", lookup);
  });
  await act(async () => {
    await workbench.commands.execute("list.select", lookup);
  });
  expect(onOpen).toHaveBeenCalledOnce();
});

test("owners that control nothing list no pods", async () => {
  await shown(
    { ...NODE_PODS, fieldSelector: null, owners: [] },
    vi.fn(),
    new OverviewStates(),
    answering(createFake(), firstBatch(POD_COLUMNS, [])),
  );
  expect(screen.getByText("No pods in prod-eu")).toBeDefined();
  expect(screen.queryByRole("grid")).toBeNull();
});

test("an empty list of an object's namespace names the context before the namespace", async () => {
  await shown(
    { ...NODE_PODS, namespace: "payments", fieldSelector: null, owners: [] },
    vi.fn(),
    new OverviewStates(),
    answering(createFake(), firstBatch(POD_COLUMNS, [])),
  );
  expect(screen.getByText("No pods in prod-eu · payments")).toBeDefined();
});

test("a sort is kept for the kind's next object", async () => {
  const states = new OverviewStates();
  await shown(NODE_PODS, vi.fn(), states);
  act(() => {
    within(screen.getByRole("columnheader", { name: "Name" }))
      .getByRole("button")
      .click();
  });
  expect(states.sort("/nodes", "core.pods")).toMatchObject({ column: "Name" });
});

test("a third click on a header goes back to the list's own order", async () => {
  const states = new OverviewStates();
  await shown(NODE_PODS, vi.fn(), states);
  for (let at = 0; at < 3; at++)
    act(() => {
      within(screen.getByRole("columnheader", { name: "Name" }))
        .getByRole("button")
        .click();
    });
  expect(states.sort("/nodes", "core.pods")).toBeNull();
});

test("a first click on CPU sorts its list descending, as in the main list", async () => {
  const states = new OverviewStates();
  await shown(NODE_PODS, vi.fn(), states);
  act(() => {
    within(screen.getByRole("columnheader", { name: "CPU" }))
      .getByRole("button")
      .click();
  });
  expect(states.sort("/nodes", "core.pods")).toEqual({
    column: "CPU",
    descending: true,
  });
});

function reads(fake: FakeBackend): boolean | undefined {
  const sent = fake.requests("list_set_window").map(({ metrics }) => metrics);
  return sent[sent.length - 1];
}

test("a node's pods show CPU and Memory and read them while the document is visible", async () => {
  const fake = viewing(createFake());
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  expect(
    screen.getAllByRole("columnheader").map((header) => header.textContent),
  ).toEqual(expect.arrayContaining(["CPU", "Memory"]));
  expect(reads(fake)).toBe(true);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(reads(fake)).toBe(false);
  hidden.mockRestore();
});

test("a list with no measures says whether it is seen as the document is hidden and shown", async () => {
  const fake = viewing(createFake());
  await shown(EVENTS, vi.fn(), new OverviewStates(), fake);
  const seen = () => {
    const said = fake.requests("list_set_window");
    return said[said.length - 1]?.seen;
  };
  expect(seen()).toBe(true);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(seen()).toBe(false);
  hidden.mockRestore();
});

function windows(fake: FakeBackend): boolean[] {
  return fake
    .requests("list_set_window")
    .map(({ metrics }) => metrics)
    .filter((metrics, at, all) => at === 0 || metrics !== all[at - 1]);
}

function measuredLate(width: number, after: number) {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private readonly report: ResizeObserverCallback) {}
      observe(target: Element) {
        setTimeout(() => {
          this.report(
            [
              {
                target,
                contentRect: new DOMRectReadOnly(0, 0, width, 600),
              } as ResizeObserverEntry,
            ],
            this,
          );
        }, after);
      }
      unobserve() {
        return undefined;
      }
      disconnect() {
        return undefined;
      }
    },
  );
}

test.each([
  ["wide", 1000],
  ["narrow", 400],
])(
  "a node's pods sorted by CPU say they read from their first window, before their width is known, and a %s one goes on reading",
  async (_, width) => {
    measuredLate(width, 500);
    const fake = viewing(createFake());
    const states = new OverviewStates();
    states.setSort("/nodes", "core.pods", { column: "CPU", descending: true });
    await shown(NODE_PODS, vi.fn(), states, fake);
    expect(windows(fake)).toEqual([true]);
    await act(() => vi.advanceTimersByTimeAsync(600));
    expect(windows(fake)).toEqual([true]);
  },
);

test("a node's pods sorted by a column that has no metric stop reading once their width leaves no CPU or Memory", async () => {
  measuredLate(400, 500);
  const fake = viewing(createFake());
  const states = new OverviewStates();
  states.setSort("/nodes", "core.pods", { column: "Name", descending: false });
  await shown(NODE_PODS, vi.fn(), states, fake);
  expect(windows(fake)).toEqual([true]);
  await act(() => vi.advanceTimersByTimeAsync(600));
  expect(windows(fake)).toEqual([true, false]);
});

test("a node's pods read nothing while their editor is not shown", async () => {
  const fake = viewing(createFake());
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake, false);
  expect(reads(fake)).toBe(false);
});

test("a node's pods hold the ack of their first batch while their editor is not shown", async () => {
  const fake = viewing(createFake());
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake, false);
  await settle(30);
  expect(rows().length).toBeGreaterThan(0);
  expect(fake.requests("list_ack")).toEqual([]);
});

test("a Metrics API that does not answer is said in the header's mark", async () => {
  await shown(
    NODE_PODS,
    vi.fn(),
    new OverviewStates(),
    answering(createFake(), (query) => ({
      ...listed(query),
      metrics: "unavailable",
    })),
  );
  await settle(30);
  expect(screen.getByRole("columnheader", { name: "CPU" }).textContent).toMatch(
    /metrics-server does not answer/,
  );
});

test("a node's pod that is not ready and restarted within the hour warns in Ready alone, and a ready one in Restarts", async () => {
  const fake = createFake();
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  const pod = (id: string, ready: string, health: string) =>
    row(id, [id, ready, "Running", "1 (46m ago)", health], {
      received: new Date().toISOString(),
    });
  act(() => {
    fake.stream("list_subscribe").push(
      firstBatch(
        [
          { name: "Name", kind: "string", priority: 0 },
          { name: "Ready", kind: "string", priority: 0 },
          { name: "Status", kind: "string", priority: 0 },
          {
            name: "Restarts",
            kind: "string",
            priority: 0,
            printsDuration: true,
          },
          { name: "Health", kind: "health", priority: 1 },
        ],
        [pod("a", "0/1", "pending"), pod("b", "1/1", "healthy")],
      ),
    );
  });
  await settle(1);
  const warns = (id: string, column: string) =>
    screen
      .getByText(id)
      .closest("[role=row]")
      ?.querySelector(
        `[data-column="${column}"] .text-warn-foreground`,
      ) instanceof Element;
  expect([warns("a", "Ready"), warns("a", "Restarts")]).toEqual([true, false]);
  expect([warns("b", "Ready"), warns("b", "Restarts")]).toEqual([false, true]);
});

test("a node's pods flash no changed cell while the list's flash setting is off, and flash it again once it is on", async () => {
  const fake = createFake();
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  const columns = [
    { name: "Name", kind: "string", priority: 0 },
    { name: "Restarts", kind: "string", priority: 0 },
  ] as const;
  const push = async (restarts: string, first = false) => {
    const upserts = [row("a", ["a", restarts])];
    act(() => {
      fake
        .stream("list_subscribe")
        .push(
          first
            ? firstBatch(columns, upserts)
            : listBatch({ total: 1, upserts }),
        );
    });
    await settle(1);
  };
  const flashes = () =>
    screen
      .getByText("a")
      .closest("[role=row]")
      ?.querySelector('[data-column="Restarts"]')
      ?.firstElementChild?.className.includes("animate-flash");

  const setFlash = async (on: boolean) => {
    act(() => {
      fake.stream("settings_watch").push(settings({ "list.flash": on }));
    });
    await settle(1);
  };

  await push("0", true);
  await setFlash(false);
  await push("1");
  expect(flashes()).toBe(false);

  await setFlash(true);
  await push("2");
  expect(flashes()).toBe(true);
});

function listWrapper(): HTMLElement {
  const wrapper = screen.getByRole("grid").parentElement?.parentElement;
  if (!wrapper) throw new Error("the list's wrapper");
  return wrapper;
}

function drawnAt(width: number): string[] {
  layout.resize(listWrapper(), width);
  return screen
    .getAllByRole("columnheader")
    .map(
      (header) => header.firstElementChild?.textContent ?? header.textContent,
    )
    .filter((title) => title !== "");
}

const WIDTHS = [1100, 900, 800, 700, 600, 500, 400, 300];

test("a node's pods give up columns in the list's order as the width falls, Ready into Status, and the name last, and take them back as it grows", async () => {
  await shown(NODE_PODS, vi.fn());
  const falling = WIDTHS.map(drawnAt);
  expect(falling).toEqual([
    [
      "Name",
      "Namespace",
      "Ready",
      "Status",
      "Restarts",
      "CPU",
      "Memory",
      "Age",
    ],
    [
      "Name",
      "Namespace",
      "Ready",
      "Status",
      "Restarts",
      "CPU",
      "Memory",
      "Age",
    ],
    ["Name", "Namespace", "Ready", "Status", "Restarts", "Age"],
    ["Name", "Namespace", "Ready", "Status", "Restarts"],
    ["Name", "Ready", "Status", "Restarts"],
    ["Name", "Ready", "Status"],
    ["Name", "Status"],
    ["Name"],
  ]);
  const rising = [...WIDTHS].reverse().map(drawnAt).reverse();
  expect(rising).toEqual(falling);
});

test("a node's pods read their CPU and Memory only while a column of them is drawn", async () => {
  const fake = viewing(createFake());
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  expect(reads(fake)).toBe(true);
  drawnAt(700);
  expect(reads(fake)).toBe(false);
  drawnAt(1000);
  expect(reads(fake)).toBe(true);
});

test("a list sorted by a column that has left says so in the name's header", async () => {
  const states = new OverviewStates();
  states.setSort("/nodes", "core.pods", { column: "CPU", descending: true });
  await shown(NODE_PODS, vi.fn(), states);
  drawnAt(700);
  expect(
    screen.getByRole("columnheader", { name: "Name" }).textContent,
  ).toMatch(/Sorted by CPU, descending: the column has no room at this width/);
});

const PANICKED: ViewState = {
  state: "error",
  error: {
    code: "internal.panic",
    kind: "internal",
    message: "Twigo stopped this list on an internal error",
  },
};

/** A fake whose first subscription of a list ends in `status`. */
function endingOnce(status: ViewState) {
  const fake = createFake();
  fake.reply("list_subscribe", (query, stream) => {
    const subscribed = fake.streams("list_subscribe").length;
    queueMicrotask(() => {
      stream.push({
        ...listed(query),
        ...(subscribed === 1 && { status }),
      });
    });
    return subscribed;
  });
  return fake;
}

test("a list that Twigo stopped offers Reopen beside Report…, and Reopen subscribes it anew", async () => {
  const fake = endingOnce(PANICKED);
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  await settle(12);
  expect(screen.getByText("This view stopped.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();
  expect(screen.queryByRole("grid")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await settle(12);
  expect(fake.streams("list_subscribe")).toHaveLength(2);
  expect(screen.getByRole("grid")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Reopen" })).toBeNull();
});

test("a list the server refuses offers no Reopen", async () => {
  const fake = endingOnce({
    state: "forbidden",
    verb: "list",
    resource: "pods",
  });
  await shown(NODE_PODS, vi.fn(), new OverviewStates(), fake);
  await settle(12);
  expect(screen.getByText("server.forbidden")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Reopen" })).toBeNull();
});
