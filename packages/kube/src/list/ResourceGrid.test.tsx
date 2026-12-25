import {
  act,
  cleanup,
  configure,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { useCallback } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Row, ViewState } from "@twigo/protocol";
import {
  context,
  createFake,
  firstBatch,
  listBatch,
  POD_COLUMNS,
  podRow,
  row,
  settings,
  type FakeBackend,
  type Pushed,
  wire,
  rowRun,
} from "@twigo/protocol/testing";
import {
  answering,
  listed,
  METERED_POD_COLUMNS,
  pods,
  restarted,
  viewing,
  serving,
} from "../../test/cluster";
import { mountKube, openList as openOnFake } from "../../test/fake";
import { hoverIcons, settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

const gridRenders = vi.hoisted(() => ({ count: 0, rows: [] as string[] }));

vi.mock("@twigo/ui", async (original) => {
  const ui = await original<typeof import("@twigo/ui")>();
  return {
    ...ui,
    DataGrid: (props: Parameters<typeof ui.DataGrid>[0]) => {
      gridRenders.count++;
      const { cell } = props;
      const counted = useCallback<typeof cell>(
        (row, column) => {
          if (column.id === "Name") gridRenders.rows.push((row as Row).id);
          return cell(row, column);
        },
        [cell],
      );
      return <ui.DataGrid {...props} cell={counted} />;
    },
  };
});

const layout = withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  gridRenders.rows = [];
});

const openList = (fake: FakeBackend = viewing(createFake()), uri?: string) =>
  openOnFake(fake, uri);

const emptied = () =>
  answering(
    createFake(),
    listBatch({
      columns: [...POD_COLUMNS],
      window: { start: 0, items: [] },
      runs: [],
    }),
  );

const refusing = (status: ViewState) =>
  answering(createFake(), listBatch({ status }));

const only = (status: string) =>
  answering(
    createFake(),
    firstBatch(METERED_POD_COLUMNS, pods(6, { statuses: [status] })),
  );

const header = (name: string) => screen.getByRole("columnheader", { name });
const template = () =>
  screen.getAllByRole("row")[0]?.style.gridTemplateColumns ?? "";
const rows = () => screen.getAllByRole("row").slice(1);
const cellOf = (row: HTMLElement | undefined, column: string) =>
  row?.querySelector<HTMLElement>(`[data-column="${column}"]`) ?? undefined;
const textOf = (row: HTMLElement | undefined, column: string) =>
  cellOf(row, column)?.textContent ?? "";
const grid = () => screen.getByRole("grid");
const key = (code: string) => {
  fireEvent.keyDown(grid(), { code, key: code });
};
const focusGrid = () => {
  act(() => {
    grid().focus();
  });
};
const openMenu = (trigger: HTMLElement) => {
  fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
};

test("rows from the window render with the server's priority-0 columns", async () => {
  await openList();
  const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
  expect(headers).toEqual([
    "",
    "Name",
    "Namespace",
    "Ready",
    "Status",
    "Restarts",
    "CPU",
    "Memory",
    "Age",
    "",
    "",
  ]);
  expect(rows().length).toBeGreaterThan(10);
});

test("clicking a header sorts by that column, then reverses, keeping rows on screen", async () => {
  const fake = serving(createFake());
  await openList(fake);
  const pods = fake.stream("list_subscribe");
  const first = listed(pods.request).upserts;
  const ready = (row: Row) => String(row.cells[2]);
  const ordered = (direction: 1 | -1) =>
    [...first].sort((a, b) => direction * ready(a).localeCompare(ready(b)));
  const push = async (direction: 1 | -1) => {
    pods.push(
      listBatch({
        total: first.length,
        window: { start: 0, items: ordered(direction).map((r) => r.id) },
        upserts: first,
      }),
    );
    await settle();
  };
  fireEvent.click(within(header("Ready")).getByRole("button"));
  expect(rows().length).toBeGreaterThan(10);
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    view: 1,
    sort: { column: "Ready", descending: false },
  });
  await push(1);
  expect(header("Ready").getAttribute("aria-sort")).toBe("ascending");
  const cells = () =>
    rows()
      .slice(0, 3)
      .map((row) => textOf(row, "Ready"));
  expect(cells()).toEqual(["0/1", "0/1", "0/1"]);
  fireEvent.click(within(header("Ready")).getByRole("button"));
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    view: 2,
    sort: { column: "Ready", descending: true },
  });
  await push(-1);
  expect(header("Ready").getAttribute("aria-sort")).toBe("descending");
  expect(cells()).toEqual(["1/1", "1/1", "1/1"]);
});

test("a third click on a header goes back to the list's own order, the worst first", async () => {
  const fake = viewing(createFake());
  await openList(fake);
  const sorts = async () => {
    fireEvent.click(within(header("Ready")).getByRole("button"));
    await settle();
    return [
      fake.requests("list_set_view").slice(-1)[0]?.sort,
      header("Ready").getAttribute("aria-sort"),
    ];
  };
  expect(await sorts()).toEqual([
    { column: "Ready", descending: false },
    "ascending",
  ]);
  expect(await sorts()).toEqual([
    { column: "Ready", descending: true },
    "descending",
  ]);
  expect(await sorts()).toEqual([null, "none"]);
});

const inDev = async (fake: FakeBackend) => {
  fake.contexts(context("dev"));
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("dev");
  });
  await settle();
  return workbench;
};

test("a space without pods shows the empty state, not an error", async () => {
  const workbench = await inDev(emptied());
  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods");
  });
  await settle(30);
  expect(screen.getByText("No pods in dev")).toBeTruthy();
});

test("an empty list names its space, then the namespaces it is narrowed to", async () => {
  const workbench = await inDev(emptied());
  act(() => {
    workbench.spaces.select("dev");
    workbench.spaces.update("dev", (state) => ({
      ...state,
      namespaces: ["payments", "auth"],
    }));
    workbench.editors.open("twigo://dev/list/v1/pods");
  });
  await settle(30);
  expect(screen.getByText("No pods in dev · payments, auth")).toBeTruthy();
  expect(
    screen.getByText("Nothing of this kind exists in these namespaces."),
  ).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods?q=api");
  });
  await settle(30);
  expect(
    screen.getByText("No matching pods in dev · payments, auth"),
  ).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods?ns=checkout");
  });
  await settle(30);
  expect(screen.getByText("No pods in dev · checkout")).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://dev/list/v1/nodes");
  });
  await settle(30);
  expect(screen.getByText("No nodes in dev")).toBeTruthy();
});

test("an empty list that leaves namespaces out speaks of the ones shown, not of where it looks", async () => {
  const workbench = await inDev(
    answering(
      createFake(),
      listBatch({
        columns: [...POD_COLUMNS],
        window: { start: 0, items: [] },
        runs: [],
        parts: {
          count: 5,
          omitted: 0,
          unready: [
            {
              part: { kind: "namespace", name: "e" },
              state: { state: "queued" },
              shown: false,
            },
          ],
        },
      }),
    ),
  );
  act(() => {
    workbench.spaces.select("dev");
    workbench.spaces.update("dev", (state) => ({
      ...state,
      namespaces: ["a", "b", "c", "d", "e"],
    }));
    workbench.editors.open("twigo://dev/list/v1/pods");
  });
  await settle(30);
  expect(screen.getByText("No pods in the namespaces shown")).toBeTruthy();
  expect(
    screen.getByText(
      "The namespaces that are not ready are left out; the note beside the filter says which.",
    ),
  ).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods?q=api");
  });
  await settle(30);
  expect(
    screen.getByText("No matching pods in the namespaces shown"),
  ).toBeTruthy();
});

test("an empty list of all namespaces that leaves some out speaks of the ones the person may list", async () => {
  const workbench = await inDev(
    answering(
      createFake(),
      listBatch({
        columns: [...POD_COLUMNS],
        window: { start: 0, items: [] },
        runs: [],
        parts: { count: 1, omitted: 11, unready: [] },
      }),
    ),
  );
  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods");
  });
  await settle(30);
  expect(
    screen.getByText("No pods in the 1 namespace you may list"),
  ).toBeTruthy();
  expect(
    screen.getByText(
      "Nothing of this kind exists in them, and these credentials may not list pods in the other 11.",
    ),
  ).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://dev/list/v1/pods?q=api");
  });
  await settle(30);
  expect(
    screen.getByText("No matching pods in the 1 namespace you may list"),
  ).toBeTruthy();
});

test("a list of all namespaces that is refused says so and offers to choose namespaces, and a selection that is refused keeps its words", async () => {
  const fake = answering(createFake(), ({ gvr, namespaced, namespaces }) =>
    listBatch({
      status: {
        state: "forbidden",
        verb: namespaced && namespaces.length === 0 ? "list" : "watch",
        resource: gvr.resource,
      },
    }),
  );
  fake.reply("namespaces_list", ["auth", "payments"]);
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle(30);
  expect(
    screen.getByText("You may not list pods in every namespace at once."),
  ).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Choose namespaces" }));
  expect(workbench.quickAccess.session?.value).toBe("ns ");

  act(() => {
    workbench.quickAccess.hide();
    workbench.editors.open("twigo://prod-eu/list/v1/pods?ns=auth");
  });
  await settle(30);
  expect(screen.getByText("You may not watch pods.")).toBeTruthy();
  expect(
    screen.queryByRole("button", { name: "Choose namespaces" }),
  ).toBeNull();
  expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/nodes");
  });
  await settle(30);
  expect(screen.getByText("You may not watch nodes.")).toBeTruthy();
});

test.each([
  [{ state: "unauthorized" }, "Sign-in needed"],
  [
    {
      state: "error",
      error: wire(
        "server.invalid",
        "field label not supported: spec.containers",
      ),
    },
    "Could not load pods",
  ],
] as const)("%o shows its own panel with a retry", async (state, title) => {
  const fake = refusing(state);
  await openList(fake);
  expect(screen.getByText(title)).toBeTruthy();
  const lists = () => fake.streams("list_subscribe").length;
  const opened = lists();
  await settle();
  expect(lists()).toBe(opened);
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await settle();
  expect(lists()).toBe(opened + 1);
  expect(screen.getByText(title)).toBeTruthy();
});

test("a scroll during a resubscribe reaches the new subscription before it shows", async () => {
  await openList();
  fireEvent.click(within(header("Ready")).getByRole("button"));
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  for (let i = 0; i < 10; i++) {
    await act(() => vi.advanceTimersByTimeAsync(50));
    act(() => {
      vi.advanceTimersToNextFrame();
    });
    if (header("Ready").getAttribute("aria-sort") === "ascending") break;
  }
  expect(header("Ready").getAttribute("aria-sort")).toBe("ascending");
  expect(rows().length).toBeGreaterThan(10);
  expect(
    rows().filter((row) => row.querySelector("[role=gridcell]") === null),
  ).toEqual([]);
});

test("under StrictMode the list subscribes once and shows rows", async () => {
  const fake = viewing(createFake());
  configure({ reactStrictMode: true });
  try {
    await openList(fake);
  } finally {
    configure({ reactStrictMode: false });
  }
  expect(
    fake.streams("list_subscribe").length -
      fake.requests("list_unsubscribe").length,
  ).toBe(1);
  expect(screen.getAllByRole("gridcell").length).toBeGreaterThan(10);
});

test("a sort changes the view on the subscription the list has and closes nothing, and unmounting leaves none open", async () => {
  const fake = viewing(createFake());
  await openList(fake);
  const subscribed = fake.streams("list_subscribe").length;
  const closed = fake.requests("list_unsubscribe").length;
  fireEvent.click(within(header("Ready")).getByRole("button"));
  await settle();
  expect(fake.streams("list_subscribe")).toHaveLength(subscribed);
  expect(fake.requests("list_unsubscribe")).toHaveLength(closed);
  const views = fake.requests("list_set_view");
  expect(views).toHaveLength(1);
  expect(views[0]).toMatchObject({ view: 1, sort: { column: "Ready" } });
  expect(header("Ready").getAttribute("aria-sort")).not.toBe("none");
  cleanup();
  await settle(1);
  expect(fake.requests("list_unsubscribe")).toHaveLength(
    fake.streams("list_subscribe").length,
  );
});

const IDS = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];

function batch(restarts: Record<string, string>, first = false) {
  return listBatch({
    total: IDS.length,
    columns: first
      ? [
          { name: "Name", kind: "string", priority: 0 },
          {
            name: "Restarts",
            kind: "string",
            priority: 0,
            printsDuration: true,
          },
        ]
      : null,
    window: first ? { start: 0, items: IDS } : null,
    runs: first ? [rowRun(IDS.length)] : null,
    upserts: Object.entries(restarts).map(([id, value]) =>
      row(id, [id, value]),
    ),
  });
}

async function listening() {
  const fake = createFake();
  await openOnFake(fake);
  const list = fake.stream("list_subscribe");
  return async (pushed: Pushed<"list_subscribe">) => {
    act(() => {
      list.push(pushed);
    });
    await settle(1);
  };
}

test("a changed cell flashes through the next batch, and a storm flashes nothing", async () => {
  const send = await listening();
  const restarts = (id: string) =>
    cellOf(
      screen.getByText(id).closest<HTMLElement>("[role=row]") ?? undefined,
      "Restarts",
    )?.firstElementChild;

  await send(batch(Object.fromEntries(IDS.map((id) => [id, "0"])), true));
  expect(restarts("a")?.className).not.toContain("animate-flash");

  await send(batch({ a: "1" }));
  const flashing = restarts("a");
  expect(flashing?.className).toContain("animate-flash");

  await send(batch({}));
  expect(restarts("a")).toBe(flashing);
  expect(restarts("a")?.className).toContain("animate-flash");

  await send(batch(Object.fromEntries(IDS.slice(1).map((id) => [id, "2"]))));
  expect(
    IDS.slice(1).filter((id) =>
      restarts(id)?.className.includes("animate-flash"),
    ),
  ).toEqual([]);
});

test("the list's flash setting turns the flash off for the next batch and on again for the one after", async () => {
  const fake = createFake();
  await openOnFake(fake);
  const list = fake.stream("list_subscribe");
  const send = async (pushed: Pushed<"list_subscribe">) => {
    act(() => {
      list.push(pushed);
    });
    await settle(1);
  };
  const flash = async (on: boolean) => {
    act(() => {
      fake.stream("settings_watch").push(settings({ "list.flash": on }));
    });
    await settle(1);
  };
  const flashes = (id: string) =>
    cellOf(
      screen.getByText(id).closest<HTMLElement>("[role=row]") ?? undefined,
      "Restarts",
    )?.firstElementChild?.className.includes("animate-flash");

  await send(batch(Object.fromEntries(IDS.map((id) => [id, "0"])), true));
  await flash(false);
  await send(batch({ a: "1" }));
  expect(flashes("a")).toBe(false);

  await flash(true);
  await send(batch({ a: "2" }));
  expect(flashes("a")).toBe(true);
});

test("a batch draws the rows whose cells it changed, and the one whose flash ended, and no other", async () => {
  const push = await listening();
  const send = async (pushed: Pushed<"list_subscribe">) => {
    gridRenders.rows = [];
    await push(pushed);
    return [...new Set(gridRenders.rows)];
  };

  expect(
    await send(batch(Object.fromEntries(IDS.map((id) => [id, "0"])), true)),
  ).toEqual(IDS);
  expect(await send(batch({ a: "1", c: "1" }))).toEqual(["a", "c"]);
  expect(await send(batch({}))).toEqual([]);
  await act(() => vi.advanceTimersByTimeAsync(1100));
  expect(await send(batch({}))).toEqual(["a", "c"]);
  expect(await send(batch({}))).toEqual([]);
});

test("a scroll that keeps rows in the window draws none of them again", async () => {
  await openList();
  const before = new Set(gridRenders.rows);
  expect(before.size).toBeGreaterThan(20);
  gridRenders.rows = [];
  grid().scrollTop = 3 * 24;
  fireEvent.scroll(grid());
  await settle(3);
  const after = new Set(gridRenders.rows);
  expect(after.size).toBeGreaterThan(0);
  expect([...after].filter((id) => before.has(id))).toEqual([]);
});

test("seconds passing render the ages and not the grid", async () => {
  const send = await listening();
  await send(
    firstBatch(
      [
        { name: "Name", kind: "string", priority: 0 },
        { name: "Age", kind: "age", priority: 0 },
      ],
      [
        row("a", ["a", null], {
          created: new Date(Date.now() - 5000).toISOString(),
        }),
      ],
    ),
  );
  const age = () =>
    textOf(
      screen.getByText("a").closest<HTMLElement>("[role=row]") ?? undefined,
      "Age",
    );
  const before = age();
  const renders = gridRenders.count;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2000);
  });
  expect(age()).not.toBe(before);
  expect(gridRenders.count).toBe(renders);
});

test("a restart's age and the end of its warning come in its cell, not in the grid", async () => {
  const send = await listening();
  await send(
    firstBatch(
      [
        { name: "Name", kind: "string", priority: 0 },
        { name: "Status", kind: "string", priority: 0 },
        {
          name: "Restarts",
          kind: "string",
          priority: 0,
          printsDuration: true,
        },
      ],
      [
        row("a", ["a", "Running", "3 (59m ago)"], {
          received: new Date().toISOString(),
        }),
      ],
    ),
  );
  const cell = () =>
    screen
      .getByText("a")
      .closest<HTMLElement>("[role=row]")
      ?.querySelector<HTMLElement>('[data-column="Restarts"]');
  expect(cell()?.textContent).toBe("359m ago");
  expect(cell()?.querySelector(".text-warn-foreground")).toBeInstanceOf(
    Element,
  );
  const renders = gridRenders.count;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(61_000);
  });
  expect(cell()?.textContent).toBe("360m ago");
  expect(cell()?.querySelector(".text-warn-foreground")).toBeNull();
  expect(gridRenders.count).toBe(renders);
});

test("the name grows as far as its names ask until an edge's drag sizes it, and the kind keeps the width", async () => {
  const fake = viewing(createFake());
  await openList(fake);
  expect(template()).toBe(
    "28px minmax(180px, 200px) 120px 56px 168px 132px 116px 124px 64px minmax(0px, 1fr) 32px",
  );
  const edge = screen.getByRole("separator", { name: "Resize Name" });
  fireEvent.pointerDown(edge, { clientX: 300, pointerId: 1 });
  fireEvent.pointerMove(edge, { clientX: 400, pointerId: 1 });
  fireEvent.pointerUp(edge, { pointerId: 1 });
  expect(template()).toBe(
    "28px 280px 120px 56px 168px 132px 116px 124px 64px minmax(0px, 1fr) 32px",
  );
  fireEvent.pointerDown(edge, { clientX: 400, pointerId: 1 });
  fireEvent.pointerMove(edge, { clientX: -1000, pointerId: 1 });
  fireEvent.pointerUp(edge, { pointerId: 1 });
  expect(template().startsWith("28px 48px ")).toBe(true);
  await settle(1);

  cleanup();
  await openList(restarted(fake, viewing(createFake())));
  expect(template().startsWith("28px 48px ")).toBe(true);
});

const GRID_WIDTH_AT_1280_WITH_SIDE_BAR = 1024;

test.each([
  ["the pods of every namespace", "prod-eu", "twigo://prod-eu/list/v1/pods"],
  [
    "the pods of one namespace",
    "prod-eu",
    "twigo://prod-eu/list/v1/pods?ns=auth",
  ],
  ["the nodes", "staging", "twigo://staging/list/v1/nodes"],
])(
  "%s need no horizontal scroll at 1280 px with the side bar open, Age whole",
  async (_, space, uri) => {
    const fake = viewing(createFake());
    fake.contexts(context("staging"));
    const workbench = await mountKube(fake);
    act(() => {
      workbench.spaces.select(space);
    });
    await settle();
    act(() => {
      workbench.editors.open(uri);
    });
    await settle();
    layout.resize(grid(), GRID_WIDTH_AT_1280_WITH_SIDE_BAR);
    for (const name of ["CPU", "Memory", "Age"]) {
      expect(header(name)).toBeTruthy();
    }
    expect(
      Number.parseInt(screen.getAllByRole("row")[0]?.style.minWidth ?? "", 10),
    ).toBeLessThanOrEqual(GRID_WIDTH_AT_1280_WITH_SIDE_BAR);
  },
);

const PODS_PRESET = "list//pods";

const shownAt = (width: number) => {
  layout.resize(grid(), width);
  return screen
    .getAllByRole("columnheader")
    .map((h) => h.firstElementChild?.textContent ?? h.textContent);
};

test("a list gives up columns as it narrows and takes back the same ones in the same order as it widens, and the person's choices stay as they were", async () => {
  const choices = JSON.stringify({
    version: 1,
    value: {
      columns: { Restarts: false, Node: true },
      widths: { Name: 200 },
    },
  });
  const fake = viewing(createFake());
  fake.reply("state_load", { app: { [PODS_PRESET]: choices }, spaces: {} });
  const workbench = await openList(fake);
  const stored = async () => {
    await act(() => workbench.state.settled());
    return fake
      .requests("state_set")
      .flat()
      .filter(({ key }) => key === PODS_PRESET);
  };
  expect(await stored()).toEqual([]);
  const widths = [1100, 900, 608, 465, 300];
  const narrowing = widths.map(shownAt);
  expect(narrowing).toEqual([
    [
      ...["", "Name", "Namespace", "Ready", "Status"],
      ...["CPU", "Memory", "Age", "Node", "", ""],
    ],
    [
      "",
      "Name",
      "Namespace",
      "Ready",
      "Status",
      "CPU",
      "Memory",
      "Age",
      "",
      "",
    ],
    ["", "Name", "Namespace", "Ready", "Status", "", ""],
    ["", "Name", "Status", "", ""],
    ["", "Name", "", ""],
  ]);
  expect(await stored()).toEqual([]);
  const widening = [...widths].reverse().map(shownAt).reverse();
  expect(widening).toEqual(narrowing);
  expect(await stored()).toEqual([]);
});

test("the last column to give way is Status, and Ready joins it first", async () => {
  await openList(only("CrashLoopBackOff"));
  expect(textOf(rows()[0], "Status")).toBe("CrashLoopBackOff");
  expect(shownAt(440)).toEqual(["", "Name", "Status", "", ""]);
  const merged = textOf(rows()[0], "Status");
  expect(merged).toMatch(/^\d+\/\d+ ?CrashLoopBackOff$/);
  expect(merged.startsWith("0/")).toBe(true);
  expect(shownAt(300)).toEqual(["", "Name", "", ""]);
});

const trackOf = (name: string) => {
  const tracks = template().match(/minmax\([^)]*\)|\S+/g) ?? [];
  const at = screen
    .getAllByRole("columnheader")
    .findIndex((each) => each.textContent === name);
  return tracks[at];
};

test("Status keeps the room that Ready's value takes when the person sized it, and what the person's drag keeps is the width without that room, never below a column's minimum", async () => {
  await openList(only("CrashLoopBackOff"));
  const drag = async (by: number) => {
    const edge = screen.getByRole("separator", { name: "Resize Status" });
    fireEvent.pointerDown(edge, { clientX: 300, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 300 + by, pointerId: 1 });
    fireEvent.pointerUp(edge, { pointerId: 1 });
    await settle(1);
  };
  await drag(40);
  expect(trackOf("Status")).toBe("208px");
  shownAt(490);
  expect(trackOf("Status")).toBe("232px");
  await drag(10);
  expect(trackOf("Status")).toBe("242px");
  shownAt(1280);
  expect(trackOf("Status")).toBe("218px");

  shownAt(490);
  await drag(-1000);
  expect(trackOf("Ready")).toBe("56px");
  expect(trackOf("Status")).toBe("48px");
  shownAt(1280);
  expect(trackOf("Status")).toBe("48px");
});

test("a sort by a column the width has dropped stays, and the Name header says so until the column is back", async () => {
  await openList();
  fireEvent.click(within(header("Memory")).getByRole("button"));
  await settle();
  const sorted = () => rows().map((row) => textOf(row, "Name"));
  const order = sorted();
  expect(header("Memory").getAttribute("aria-sort")).toBe("descending");
  expect(screen.queryByText(/^Sorted by /)).toBeNull();

  expect(shownAt(600)).toEqual([
    "",
    "Name",
    "Ready",
    "Status",
    "Restarts",
    "",
    "",
  ]);
  await settle();
  expect(sorted()).toEqual(order);
  expect(
    screen.getByText(
      "Sorted by Memory, descending: the column has no room at this width.",
    ),
  ).toBeTruthy();

  layout.resize(grid(), 1280);
  await settle();
  expect(header("Memory").getAttribute("aria-sort")).toBe("descending");
  expect(sorted()).toEqual(order);
  expect(screen.queryByText(/^Sorted by /)).toBeNull();
});

test("a width change renders the grid once, for every row at once, and the same width renders nothing", async () => {
  await openList();
  const renders = gridRenders.count;
  layout.resize(grid(), 900);
  expect(gridRenders.count).toBe(renders + 1);
  layout.resize(grid(), 900);
  expect(gridRenders.count).toBe(renders + 1);
});

test("a double click on a header's edge fits the column to its widest text or its title, narrowing it too", async () => {
  const measured = (element: Element) => element.textContent.length * 10;
  Object.defineProperty(HTMLElement.prototype, "getBoundingClientRect", {
    configurable: true,
    value(this: HTMLElement) {
      return this.hasAttribute("data-fit") ||
        this.hasAttribute("data-fit-header")
        ? new DOMRect(0, 0, measured(this), 10)
        : Element.prototype.getBoundingClientRect.call(this);
    },
  });
  try {
    await openList();
    const edge = screen.getByRole("separator", { name: "Resize Name" });
    fireEvent.pointerDown(edge, { clientX: 300, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 700, pointerId: 1 });
    fireEvent.pointerUp(edge, { pointerId: 1 });
    expect(template().startsWith("28px 580px ")).toBe(true);
    const name = Math.max(
      ...rows().map((row) => textOf(row, "Name").length * 10 + 16),
    );
    expect(name).toBeLessThan(580);
    fireEvent.doubleClick(edge);
    await settle(1);
    expect(template()).toBe(
      `28px ${String(name)}px 120px 56px 168px 132px 116px 124px 64px minmax(0px, 1fr) 32px`,
    );

    const ready = Math.max(
      ...rows().map((row) => textOf(row, "Ready").length * 10 + 16),
    );
    expect(ready).toBeLessThan("Ready".length * 10 + 32);
    fireEvent.doubleClick(
      screen.getByRole("separator", { name: "Resize Ready" }),
    );
    await settle(1);
    expect(template()).toBe(
      `28px ${String(name)}px 120px 83px 168px 132px 116px 124px 64px minmax(0px, 1fr) 32px`,
    );
  } finally {
    Reflect.deleteProperty(HTMLElement.prototype, "getBoundingClientRect");
  }
});

test("filters that match nothing say so and offer to clear them", async () => {
  const fake = answering(createFake(), firstBatch(METERED_POD_COLUMNS, []));
  await openList(fake, "twigo://prod-eu/list/v1/pods?q=no-such-pod");
  expect(screen.getByText("No matching pods in prod-eu")).toBeTruthy();
  expect(screen.queryByText("No pods in prod-eu")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    text: null,
  });
  const list = fake.stream("list_subscribe");
  list.push(listed(list.request));
  await settle();
  expect(screen.queryByText("No matching pods in prod-eu")).toBeNull();
  expect(rows().length).toBeGreaterThan(10);
  expect(screen.getByRole("textbox", { name: "Filter rows" })).toHaveProperty(
    "value",
    "",
  );
});

test("j moves on from the selected row after it scrolled out of the window", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  await settle();
  key("KeyJ");
  await settle();
  grid().scrollTop = 0;
  fireEvent.scroll(grid());
  await settle();
  const selected = rows().filter(
    (row) => row.getAttribute("aria-selected") === "true",
  );
  expect(selected.map((row) => row.getAttribute("aria-rowindex"))).toEqual([
    "3",
  ]);
});

test("a filter typed while j waits for its row drops the move", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  const first = textOf(rows()[0], "Name");
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  await settle();
  key("KeyJ");
  fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
    target: { value: "auth" },
  });
  await settle();
  grid().scrollTop = 0;
  fireEvent.scroll(grid());
  await settle();
  const selected = rows().filter(
    (row) => row.getAttribute("aria-selected") === "true",
  );
  expect(selected.map((row) => textOf(row, "Name"))).toEqual([first]);
});

test("j pressed after a sort is asked, before its rows arrive, is dropped with the rows it was for", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  const first = textOf(rows()[0], "Name");
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  await settle();
  fireEvent.click(within(header("Ready")).getByRole("button"));
  key("KeyJ");
  await settle();
  grid().scrollTop = 0;
  fireEvent.scroll(grid());
  await settle();
  const selected = rows()
    .filter((row) => row.getAttribute("aria-selected") === "true")
    .map((row) => textOf(row, "Name"));
  expect(selected.filter((name) => name !== first)).toEqual([]);
});

test("a health picked while j waits for its row drops the move", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  const first = textOf(rows()[0], "Name");
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  await settle();
  key("KeyJ");
  fireEvent.click(
    within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
      "button",
      { name: /^Healthy/ },
    ),
  );
  await settle();
  grid().scrollTop = 0;
  fireEvent.scroll(grid());
  await settle();
  const selected = rows()
    .filter((row) => row.getAttribute("aria-selected") === "true")
    .map((row) => textOf(row, "Name"));
  expect(selected.filter((name) => name !== first)).toEqual([]);
});

const selectedNames = () =>
  rows()
    .filter((row) => row.getAttribute("aria-selected") === "true")
    .map((row) => textOf(row, "Name"));

test("a health in the URI asks for its words from the start, and counts that change ask nothing again", async () => {
  const fake = createFake();
  await openOnFake(fake, "twigo://prod-eu/list/v1/pods?h=warn");
  const list = fake.stream("list_subscribe");
  expect(list.request.values).toEqual({
    column: "Health",
    values: ["pending"],
  });
  for (const pending of [3, 4]) {
    act(() => {
      list.push(
        firstBatch([...POD_COLUMNS], [podRow("web-1", { status: "Pending" })], {
          counts: [{ value: "pending", count: pending }],
        }),
      );
    });
    await settle(2);
  }
  expect(fake.requests("list_set_view")).toEqual([]);
});

test("j pressed after a health is picked, before its rows arrive, is dropped with the rows it was for", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  const first = textOf(rows()[0], "Name");
  grid().scrollTop = 3000 * 24;
  fireEvent.scroll(grid());
  await settle();
  fireEvent.click(
    within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
      "button",
      { name: /^Healthy/ },
    ),
  );
  key("KeyJ");
  await settle();
  grid().scrollTop = 0;
  fireEvent.scroll(grid());
  await settle();
  expect(selectedNames().filter((name) => name !== first)).toEqual([]);
});

async function choose(column: string) {
  openMenu(screen.getByRole("button", { name: "Choose columns" }));
  fireEvent.click(screen.getByRole("menuitem", { name: column }));
  fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
  await settle(1);
}

test("the first subscription already carries the column choices the text filter follows", async () => {
  const fake = viewing(createFake());
  const workbench = await openList(fake);
  await choose("IP");
  const before = fake.streams("list_subscribe").length;
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods?q=10.244.");
  });
  await settle();
  expect(
    fake
      .streams("list_subscribe")
      .slice(before)
      .map(({ request }) => request.columns),
  ).toEqual([{ IP: true }]);
});

test("a failing row carries its tone, a name reads in its parts, and restarts read as a count and its age", async () => {
  await openList(
    answering(createFake(), firstBatch(METERED_POD_COLUMNS, pods(14))),
  );
  const parts = (row: HTMLElement | undefined, column: string) =>
    [
      ...(cellOf(row, column)?.querySelectorAll(":scope > span span") ?? []),
    ].filter((part) => part.children.length === 0);
  const withStatus = (status: string) =>
    rows().find((row) => textOf(row, "Status") === status);

  const running = rows().find((row) => textOf(row, "Status") === "Running");
  expect(running?.hasAttribute("data-tone")).toBe(false);
  const whole = textOf(running, "Name");
  const last = whole.lastIndexOf("-") + 1;
  const cut = whole.lastIndexOf("-", last - 2) + 1;
  const name = parts(running, "Name");
  expect(name.map((part) => part.textContent)).toEqual([
    whole.slice(0, cut),
    whole.slice(cut, last),
    whole.slice(last),
  ]);
  expect(name[1]?.textContent).toMatch(/^[0-9a-z]+-$/);
  expect(name[2]?.textContent).toMatch(/^[0-9a-z]{5}$/);

  const failing = withStatus("CrashLoopBackOff");
  expect(textOf(failing, "Status")).toBe("CrashLoopBackOff");
  expect(failing?.getAttribute("data-tone")).toBe("error");
  const restarts = parts(failing, "Restarts").map((part) => part.textContent);
  expect(restarts).toHaveLength(2);
  expect(restarts[0]).toMatch(/^\d+$/);
  expect(restarts[1]).toMatch(/^(\d+[smhd])+ ago$/);

  const pending = withStatus("Pending");
  expect(textOf(pending, "Status")).toBe("Pending");
  expect(pending?.getAttribute("data-tone")).toBe("warn");
});

test("a Deployments list takes each row's health from the column the core joins: the row carries the tone, its Ready the same, the counts count it, and nothing draws the column", async () => {
  const columns = [
    { name: "Name", kind: "string", priority: 0 },
    { name: "Ready", kind: "string", priority: 0 },
    { name: "Health", kind: "health", priority: 1 },
  ] as const;
  const fake = answering(
    createFake(),
    firstBatch(
      [...columns],
      [
        row("checkout-api", ["checkout-api", "3/5", "failing"]),
        row("search", ["search", "1/2", "pending"]),
        row("web", ["web", "2/2", "healthy"]),
      ],
      {
        counts: [
          { value: "healthy", count: 1 },
          { value: "failing", count: 1 },
          { value: "pending", count: 1 },
        ],
      },
    ),
  );
  await openList(fake, "twigo://prod-eu/list/apps/v1/deployments");
  expect([
    ...new Set(
      fake
        .streams("list_subscribe")
        .filter(({ request }) => request.gvr.resource === "deployments")
        .map(({ request }) => request.countBy),
    ),
  ]).toEqual(["Health"]);
  expect(screen.queryByRole("columnheader", { name: "Health" })).toBeNull();
  const named = (name: string) =>
    rows().find((each) => textOf(each, "Name") === name);
  expect(named("checkout-api")?.getAttribute("data-tone")).toBe("error");
  expect(named("search")?.getAttribute("data-tone")).toBe("warn");
  expect(named("web")?.hasAttribute("data-tone")).toBe(false);
  expect(
    cellOf(named("checkout-api"), "Pods")?.querySelector(".text-error")
      ?.textContent,
  ).toBe("3/5");
  expect(
    cellOf(named("search"), "Pods")?.querySelector(".text-warn-foreground")
      ?.textContent,
  ).toBe("1/2");
  expect(cellOf(named("web"), "Health")).toBeUndefined();
  openMenu(screen.getByRole("button", { name: "Choose columns" }));
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toEqual(["Pods"]);
});

test("a pod that is not ready and restarted within the hour warns in Ready alone, and a ready one in Restarts", async () => {
  const send = await listening();
  const pod = (id: string, ready: string, health: string) =>
    row(id, [id, ready, "Running", "1 (46m ago)", health], {
      received: new Date().toISOString(),
    });
  await send(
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
  const warns = (id: string, column: string) =>
    cellOf(
      screen.getByText(id).closest<HTMLElement>("[role=row]") ?? undefined,
      column,
    )?.querySelector(".text-warn-foreground") instanceof Element;
  expect([warns("a", "Ready"), warns("a", "Restarts")]).toEqual([true, false]);
  expect([warns("b", "Ready"), warns("b", "Restarts")]).toEqual([false, true]);
});

const groupHeaders = () =>
  rows().filter((row) => row.hasAttribute("aria-expanded"));
const groupOf = (row: HTMLElement) =>
  [...row.querySelectorAll("[role=gridcell] > span")].map(
    (part) => part.textContent,
  );
const stripCount = (health: string) =>
  Number(
    screen
      .getByRole("button", { name: new RegExp(`^${health}`) })
      .textContent.slice(health.length)
      .replace(/,/g, ""),
  );

async function groupBy(column: string) {
  openMenu(screen.getByRole("button", { name: "Group rows" }));
  fireEvent.click(screen.getByRole("menuitem", { name: column }));
  await settle();
}

function byNamespace(
  collapsed: readonly string[] = [],
): Pushed<"list_subscribe"> {
  const held = pods(25);
  const inNamespace = (row: Row) => String(row.cells[1]);
  const names = [...new Set(held.map(inNamespace))].sort();
  const of = (name: string) => held.filter((row) => inNamespace(row) === name);
  const counts = (members: readonly Row[]) => {
    const tally = new Map<string, number>();
    for (const row of members) {
      const health = String(row.cells[row.cells.length - 1]);
      tally.set(health, (tally.get(health) ?? 0) + 1);
    }
    return [...tally]
      .map(([value, count]) => ({ value, count }))
      .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value));
  };
  const open = (name: string) => !collapsed.includes(name);
  return listBatch({
    total: held.length,
    counts: counts(held),
    upserts: held,
    window: {
      start: 0,
      items: names.flatMap((name) => [
        { group: name, open: open(name) },
        ...(open(name) ? of(name).map(({ id }) => id) : []),
      ]),
    },
    runs: names.flatMap((name) => [
      { of: "group", lined: false, count: 1 },
      ...(open(name) ? [rowRun(of(name).length)] : []),
    ]),
    groups: names.map((value) => ({
      id: value,
      rows: of(value).length,
      counts: counts(of(value)),
      workload: null,
    })),
  });
}

test("grouping by Namespace puts each group's rows under a header with its counts, and hides the column", async () => {
  const fake = serving(createFake());
  await openList(fake);
  await groupBy("Namespace");
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    groupBy: { column: "Namespace", closed: false, toggled: [] },
  });
  fake.stream("list_subscribe").push(byNamespace());
  await settle();
  expect(screen.queryByRole("columnheader", { name: "Namespace" })).toBeNull();
  const shown = rows();
  const [first] = shown;
  expect(first && groupOf(first)[0]).toBe("auth");
  const next = shown.findIndex(
    (row, index) => index > 0 && row.hasAttribute("aria-expanded"),
  );
  const auth = shown.slice(1, next < 0 ? undefined : next);
  expect(auth).toHaveLength(5);
  expect(
    auth.filter((row) => !textOf(row, "Name").startsWith("auth-")),
  ).toEqual([]);

  const groups = groupHeaders().map(groupOf);
  expect(groups.map(([value]) => value)).toEqual([
    "auth",
    "checkout",
    "ledger",
    "payments",
    "search",
  ]);
  const sum = (word: string) =>
    groups.reduce((total, parts) => {
      const part = parts.find((text) => text.endsWith(` ${word}`));
      return total + Number(part?.split(" ")[0]?.replace(/,/g, "") ?? 0);
    }, 0);
  expect(sum("pods")).toBe(25);
  expect(sum("failing")).toBe(stripCount("Failing"));
  expect(sum("pending")).toBe(stripCount("Pending"));
  expect(sum("failing")).toBeGreaterThan(0);
  expect(sum("pending")).toBeGreaterThan(0);
});

test("a pod's name follows its icon in a flat list and in a group, as a workload's does", async () => {
  const icons = () =>
    rows()
      .filter((row) => !row.hasAttribute("aria-expanded"))
      .map((row) => row.querySelectorAll('[data-column="Name"] svg').length);
  const fake = serving(createFake());
  await openList(fake);
  expect(new Set(icons())).toEqual(new Set([1]));
  await groupBy("Namespace");
  fake.stream("list_subscribe").push(byNamespace());
  await settle();
  expect(new Set(icons())).toEqual(new Set([1]));
});

test("a header's click folds its group, Left goes from a row to its header, and the kind keeps the grouping", async () => {
  const fake = serving(createFake());
  await openList(fake);
  const pods = fake.stream("list_subscribe");
  await groupBy("Namespace");
  pods.push(byNamespace());
  await settle();
  const [auth] = groupHeaders();
  if (!auth) throw new Error("no groups");
  fireEvent.click(auth);
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    groupBy: { column: "Namespace", closed: false, toggled: ["auth"] },
  });
  pods.push(byNamespace(["auth"]));
  await settle();
  const [folded, checkout, firstOfCheckout, secondOfCheckout] = rows();
  expect(folded && groupOf(folded)[0]).toBe("auth");
  expect(folded?.getAttribute("aria-expanded")).toBe("false");
  expect(checkout && groupOf(checkout)[0]).toBe("checkout");
  expect(textOf(firstOfCheckout, "Name").startsWith("checkout-")).toBe(true);

  focusGrid();
  key("KeyJ");
  key("KeyJ");
  await settle(2);
  key("KeyJ");
  await settle(2);
  const selected = () =>
    rows().filter((row) => row.getAttribute("aria-selected") === "true");
  expect(selected().map((row) => textOf(row, "Name"))).toEqual([
    textOf(secondOfCheckout, "Name"),
  ]);
  key("ArrowLeft");
  await settle(2);
  expect(selected().map((row) => groupOf(row)[0])).toEqual(["checkout"]);
  key("ArrowLeft");
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    groupBy: {
      column: "Namespace",
      closed: false,
      toggled: ["auth", "checkout"],
    },
  });
  pods.push(byNamespace(["auth", "checkout"]));
  await settle();
  expect(groupHeaders()[1]?.getAttribute("aria-expanded")).toBe("false");

  cleanup();
  const next = restarted(fake, serving(createFake()));
  await openList(next);
  next.stream("list_subscribe").push(byNamespace());
  await settle();
  expect(screen.queryByRole("columnheader", { name: "Namespace" })).toBeNull();
  expect(groupHeaders().map((row) => groupOf(row)[0])[0]).toBe("auth");
  expect(
    within(
      screen.getByRole("button", { name: "Group rows: Namespace" }),
    ).getByText("Namespace"),
  ).toBeTruthy();
});

test("a hovered row's verbs read that row's own state, not the selected row's", async () => {
  const fake = createFake();
  fake.contexts(context("dev"));
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("dev");
  });
  await settle(2);
  act(() => {
    workbench.editors.open("twigo://dev/list/v1/nodes");
  });
  await settle();
  const node = (name: string, status: string) =>
    row(`dev/${name}`, [name, status, "v1.37.1"]);
  act(() => {
    fake.stream("list_subscribe").push(
      firstBatch(
        [
          { name: "Name", kind: "string", priority: 0 },
          { name: "Status", kind: "string", priority: 0 },
          { name: "Version", kind: "string", priority: 0 },
        ],
        [
          node("a", "Ready,SchedulingDisabled"),
          node("b", "Ready"),
          node("c", "Ready,SchedulingDisabled"),
        ],
      ),
    );
  });
  await settle(1);
  focusGrid();
  key("KeyJ");
  await settle(1);
  expect(selectedNames()).toEqual(["a"]);
  const icons = (name: string) => {
    const row = rows().find((each) => textOf(each, "Name") === name);
    if (!row) throw new Error(`no row ${name}`);
    fireEvent.pointerEnter(row);
    return row;
  };
  const ready = icons("b");
  await settle(2);
  expect(hoverIcons(ready)).toEqual(["Cordon", "Drain"]);
  fireEvent.pointerLeave(ready);
  const cordoned = icons("c");
  await settle(2);
  expect(hoverIcons(cordoned)).toEqual(["Uncordon", "Drain"]);
});
