import {
  act,
  cleanup,
  configure,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  extensions,
  listBatch,
  row,
  RESOURCES,
  wire,
  type FakeBackend,
  rowRun,
} from "@twigo/protocol/testing";
import { IpcError } from "@twigo/protocol";
import type { QuickAccessContext, Workbench } from "@twigo/workbench";
import {
  listed,
  pods,
  POD_COUNTS,
  restarted,
  serving,
  viewing,
} from "../../test/cluster";
import {
  installing,
  mountKube,
  openList as openOn,
  spoken,
  used,
} from "../../test/fake";
import { renderPlaces } from "../../test/places";
import { hoverIcons, settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { click } from "@twigo/workbench/testing";
import { DWELL_MS } from "../Details";
import { PODS } from "../kinds";
import { parseListUri } from "../uri";

vi.mock("../edit/YamlEditor", () => ({ default: () => <div /> }));

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const openList = (fake: FakeBackend = viewing(createFake()), uri?: string) =>
  openOn(fake, uri);

const NOWHERE: QuickAccessContext = { lookup: () => undefined };
const rows = () => screen.getAllByRole("row").slice(1);
const cellOf = (row: HTMLElement | undefined, column: string) =>
  row?.querySelector(`[data-column="${column}"]`)?.textContent ?? "";
const nameOf = (row: HTMLElement | undefined) => cellOf(row, "Name");
const statusOf = (row: HTMLElement) => cellOf(row, "Status");
const details = () =>
  screen.queryByRole("complementary", { name: "Pod details" });
const shown = () => {
  const aside = details();
  if (!aside) throw new Error("no details");
  return aside;
};
const grid = () => screen.getByRole("grid");
const focusGrid = () => {
  act(() => {
    grid().focus();
  });
};
const key = (code: string, init: KeyboardEventInit = {}) => {
  fireEvent.keyDown(grid(), { code, key: code, ...init });
};
const health = (name: string) =>
  within(screen.getByRole("group", { name: "Rows by health" })).getByRole(
    "button",
    { name: new RegExp(`^${name}`) },
  );
const filterField = () => screen.getByRole("textbox", { name: "Filter rows" });
const doubleClick = (row: HTMLElement) => {
  fireEvent.mouseDown(row, { detail: 1 });
  fireEvent.click(row, { detail: 1 });
  fireEvent.mouseDown(row, { detail: 2 });
  fireEvent.click(row, { detail: 2 });
  fireEvent.doubleClick(row, { detail: 2 });
};
const openMenu = (trigger: HTMLElement) => {
  fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
};
const clipboard = () => {
  const writeText = vi.fn((_text: string) => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  return writeText;
};

test("a click opens the row's details over the list, arrows follow, Escape closes", async () => {
  await openList();
  expect(details()).toBeNull();
  const [first, second] = rows();
  if (!first || !second) throw new Error("no rows");
  fireEvent.click(first);
  expect(details()?.textContent).toContain(nameOf(first));
  focusGrid();
  key("KeyJ");
  await settle(2);
  expect(details()?.textContent).toContain(nameOf(second));
  key("Escape");
  expect(details()).toBeNull();
});

test("a list and its tab are called as an extension places the kind, and follow the set while the list is open", async () => {
  const scenes = (title: string) =>
    used("simulation", [
      spoken("kwok.x-k8s.io", "Stage", "stages", {
        group: "Simulation",
        title,
      }),
    ]);
  const fake = installing([scenes("Scenes")], viewing(createFake()));
  await openList(fake, "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages");
  const called = () => [
    document.querySelector(".twigo-tab-title")?.textContent,
    document.querySelector("[role=grid]")?.getAttribute("aria-label"),
  ];
  expect(called()).toEqual(["Scenes", "Scenes"]);
  const asked = fake.requests("list_subscribe").length;

  fake.stream("extensions_watch").push(extensions(scenes("Acts")));
  await settle();
  expect(called()).toEqual(["Acts", "Acts"]);
  fake.stream("extensions_watch").push(extensions());
  await settle();
  expect(called()).toEqual(["Stages", "Stages"]);
  expect(fake.requests("list_subscribe")).toHaveLength(asked);
});

test("an editor that takes the focus back gives it to the list's grid, where the list keys work", async () => {
  const workbench = await openList();
  act(() => {
    (document.activeElement as HTMLElement | null)?.blur();
  });
  expect(document.activeElement).toBe(document.body);
  act(() => {
    workbench.editors.keepFocus("editor");
  });
  expect(document.activeElement).toBe(grid());
});

function withLateDiscovery() {
  const fake = viewing(createFake());
  const held: (() => void)[] = [];
  fake.reply("resources_watch", (id, stream) => {
    held.push(() => {
      stream.push({
        state: "ready",
        cluster: `https://${id}.example:6443`,
        resources: [...RESOURCES],
      });
    });
    return null;
  });
  return {
    fake,
    arrive: () => {
      for (const deliver of held.splice(0)) deliver();
    },
  };
}

test("a list that opens takes the focus when its grid mounts with the data", async () => {
  const { fake, arrive } = withLateDiscovery();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  expect(screen.queryByRole("grid")).toBeNull();
  act(arrive);
  await settle();
  expect(document.activeElement).toBe(grid());
});

test("a grid that mounts after the focus moved on leaves it where it is", async () => {
  const { fake, arrive } = withLateDiscovery();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  const elsewhere = document.body.appendChild(document.createElement("button"));
  act(() => {
    elsewhere.focus();
  });
  act(arrive);
  await settle();
  expect(grid()).toBeTruthy();
  expect(document.activeElement).toBe(elsewhere);
  elsewhere.remove();
});

test("Enter on the selected row opens its details", async () => {
  await openList();
  focusGrid();
  key("KeyJ");
  await settle(2);
  expect(details()).toBeNull();
  key("Enter");
  expect(details()).not.toBeNull();
});

const FAILING = ["CrashLoopBackOff", "Error", "ImagePullBackOff"];

const viewed = (fake: FakeBackend) =>
  fake.requests("list_set_view").slice(-1)[0];

function narrowedTo(statuses: readonly string[]) {
  const found = pods(12, { statuses });
  return listBatch({
    total: found.length,
    window: { start: 0, items: found.map(({ id }) => id) },
    runs: [rowRun(found.length)],
    upserts: found,
    counts: [...POD_COUNTS],
  });
}

test("a health asks for its values and shows the rows the core answers with, every count staying, All counting every row", async () => {
  const fake = serving(createFake());
  await openList(fake);
  const list = fake.stream("list_subscribe");
  const counts = () =>
    ["All", "Failing", "Pending", "Healthy"].map(
      (name) => health(name).textContent,
    );
  const before = counts();
  expect(before[0]).toBe("All5,000");
  fireEvent.click(health("Failing"));
  await settle();
  expect(health("Failing").getAttribute("aria-pressed")).toBe("true");
  expect(viewed(fake)?.values).toEqual({
    column: "Health",
    values: ["failing"],
  });
  act(() => {
    list.push(narrowedTo(FAILING));
  });
  await settle();
  expect(rows().map(nameOf)).toEqual(
    pods(12, { statuses: FAILING }).map(({ cells }) => String(cells[0])),
  );
  expect(counts()).toEqual(before);
  fireEvent.click(health("All"));
  await settle();
  expect(viewed(fake)?.values).toBeNull();
  act(() => {
    list.push(listed(list.request));
  });
  await settle();
  expect(counts()).toEqual(before);
});

test("a list says how many of its rows an extension could not tell the health of, and no more once it told every one", async () => {
  const fake = serving(createFake());
  await openList(fake);
  const list = fake.stream("list_subscribe");
  const said = async (unread: number) => {
    act(() => {
      list.push(
        listBatch({
          total: 5000,
          health_unread: {
            rows: unread,
            extension: "Cluster API",
            message: "no such key: phase",
          },
        }),
      );
    });
    await settle();
    return screen.queryAllByText(/^Health unknown/)[0]?.textContent;
  };
  expect(await said(3)).toBe("Health unknown for 3 rows");
  expect(await said(0)).toBeUndefined();
});

test("All on a list whose URI picks a health asks for every row", async () => {
  const fake = serving(createFake());
  await openList(fake, "twigo://prod-eu/list/v1/pods?h=warn");
  const list = fake.stream("list_subscribe");
  expect(health("Pending").getAttribute("aria-pressed")).toBe("true");
  expect(list.request.values).toEqual({
    column: "Health",
    values: ["pending"],
  });
  fireEvent.click(health("All"));
  await settle();
  expect(health("All").getAttribute("aria-pressed")).toBe("true");
  expect(viewed(fake)?.values).toBeNull();
  act(() => {
    list.push(listed(list.request));
  });
  await settle();
  expect(health("All").textContent).toBe("All5,000");
});

test("/ in the list focuses the filter field, whose text the list asks the core for and shows the rows it answers with", async () => {
  const fake = serving(createFake());
  await openList(fake);
  focusGrid();
  key("Slash");
  expect(document.activeElement).toBe(filterField());
  fireEvent.change(filterField(), { target: { value: "ImagePullBackOff" } });
  await settle();
  expect(viewed(fake)?.text).toBe("ImagePullBackOff");
  act(() => {
    fake.stream("list_subscribe").push(narrowedTo(["ImagePullBackOff"]));
  });
  await settle();
  expect(rows().map(statusOf)).toEqual(Array(12).fill("ImagePullBackOff"));
});

test("the filter field takes the focus when / asks for it, not each time the list shows again", async () => {
  const workbench = await openList();
  const pods = "twigo://prod-eu/list/v1/pods";
  const object = `twigo://prod-eu/object//v1/pods/${cellOf(rows()[0], "Namespace")}/${nameOf(rows()[0])}`;
  focusGrid();
  key("Slash");
  expect(document.activeElement).toBe(filterField());

  for (const other of ["twigo://prod-eu/list/v1/nodes", object]) {
    act(() => {
      workbench.editors.open(other, { preview: false });
    });
    await settle();
    act(() => {
      if (document.activeElement instanceof HTMLElement)
        document.activeElement.blur();
    });
    act(() => {
      workbench.editors.open(pods);
    });
    await settle();
    expect(document.activeElement).not.toBe(filterField());
  }

  focusGrid();
  key("Slash");
  expect(document.activeElement).toBe(filterField());
});

test("a row's actions button and a right click run the resource commands on that row", async () => {
  const writeText = clipboard();
  await openList();
  const second = rows()[1];
  if (!second) throw new Error("no rows");
  const name = nameOf(second);
  const namespace = cellOf(second, "Namespace");
  expect(name).not.toBe("");
  expect(namespace).not.toBe("");
  fireEvent.pointerEnter(second);
  const trigger = within(second).getByRole("button", { name: "Row actions" });
  openMenu(trigger);
  fireEvent.click(
    screen.getByRole("menuitem", { name: "Copy Namespace/Name" }),
  );
  await settle(1);
  expect(writeText).toHaveBeenCalledWith(`${namespace}/${name}`);

  const third = rows()[2];
  if (!third) throw new Error("no rows");
  fireEvent.contextMenu(third);
  fireEvent.click(screen.getByRole("menuitem", { name: "Open Details" }));
  await settle(1);
  expect(details()?.textContent).toContain(nameOf(third));
});

test("a row's hover shows its first two pinned verbs before any row is selected, and they act on their own row, not the selected one", async () => {
  const workbench = await openList();
  const execute = vi.spyOn(workbench.commands, "execute");
  const second = rows()[1];
  if (!second) throw new Error("no rows");
  expect(
    rows().filter((row) => row.getAttribute("aria-selected") === "true"),
  ).toEqual([]);
  fireEvent.pointerEnter(second);
  await settle(2);
  expect(hoverIcons(second)).toEqual(["Logs", "Shell"]);
  fireEvent.pointerLeave(second);

  focusGrid();
  key("KeyJ");
  await settle(2);
  const third = rows()[2];
  if (!third) throw new Error("no rows");
  expect(rows()[0]?.getAttribute("aria-selected")).toBe("true");
  expect(details()).toBeNull();
  fireEvent.pointerEnter(third);
  await settle(2);
  fireEvent.click(within(third).getByRole("button", { name: "Logs" }));
  await settle(2);
  expect(execute).toHaveBeenCalledWith(
    "k8s.logs.open",
    expect.anything(),
    expect.objectContaining({
      namespace: cellOf(third, "Namespace"),
      name: nameOf(third),
    }),
  );
  expect(nameOf(third)).not.toBe(nameOf(rows()[0]));
});

test("beside docked details a list with room shows a hovered row's icons on every row but the selected one, whose details show them", async () => {
  await openList();
  fireEvent.click(rows()[0] ?? document.body);
  await settle(2);
  expect(details()?.className).not.toContain("absolute");
  const [selected, other] = [rows()[0], rows()[2]];
  if (!selected || !other) throw new Error("no rows");
  expect(selected.getAttribute("aria-selected")).toBe("true");
  fireEvent.pointerEnter(other);
  await settle(2);
  expect(hoverIcons(other)).toEqual(["Logs", "Shell"]);
  fireEvent.pointerLeave(other);
  fireEvent.pointerEnter(selected);
  await settle(2);
  expect(hoverIcons(selected)).toEqual([]);
});

test("the column chooser shows a wide column, and the kind keeps the choice", async () => {
  const fake = viewing(createFake());
  await openList(fake);
  expect(screen.queryByRole("columnheader", { name: "IP" })).toBeNull();
  openMenu(screen.getByRole("button", { name: "Choose columns" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "IP" }));
  fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
  await settle(1);
  expect(screen.getByRole("columnheader", { name: "IP" })).toBeTruthy();

  cleanup();
  await openList(restarted(fake, viewing(createFake())));
  expect(screen.getByRole("columnheader", { name: "IP" })).toBeTruthy();
});

test("two lists of a space keep their own selected row for the details and the row commands", async () => {
  const writeText = clipboard();
  const workbench = await openList();
  const all = nameOf(rows()[0]);
  expect(all).not.toBe("");
  fireEvent.click(rows()[0] ?? document.body);
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods?ns=payments");
  });
  await settle();
  const payments = nameOf(rows()[1]);
  expect(payments).not.toBe(all);
  fireEvent.click(rows()[1] ?? document.body);
  expect(details()?.textContent).toContain(payments);

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  expect(details()?.textContent).toContain(all);
  fireEvent.click(
    within(details() ?? document.body).getByRole("button", {
      name: "Copy Name",
    }),
  );
  await settle(1);
  expect(writeText).toHaveBeenCalledWith(all);
});

test("a list whose space comes back keeps its health and subscribes with that health's values", async () => {
  const fake = viewing(createFake());
  fake.contexts(context("staging"));
  const workbench = await openList(fake);
  fireEvent.click(health("Failing"));
  await settle();
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle();
  const before = fake.streams("list_subscribe").length;
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  await settle();
  expect(health("Failing").getAttribute("aria-pressed")).toBe("true");
  expect(
    fake
      .streams("list_subscribe")
      .slice(before)
      .map(({ request }) => request.values?.values),
  ).toEqual([["failing"]]);
  expect(rows().length).toBeGreaterThan(0);
});

test("going to a pod again shows its details again after they were closed", async () => {
  const workbench = await openList();
  const provider = workbench.quickAccess.resolve("auth-api-12en3")?.provider;
  if (!provider) throw new Error("no provider");
  const goTo = async () => {
    const pending = provider.items("auth-api-12en3", NOWHERE);
    await settle();
    const [first] = await pending;
    if (!first) throw new Error("no pods");
    await act(() => provider.accept(first, "auth-api-12en3", NOWHERE));
    await settle();
    return first.label;
  };
  const name = await goTo();
  expect(details()?.textContent).toContain(name);
  fireEvent.click(screen.getByRole("button", { name: "Close details" }));
  expect(details()).toBeNull();
  await goTo();
  expect(details()?.textContent).toContain(name);

  fireEvent.change(filterField(), { target: { value: "" } });
  await settle();
  const other = rows().find((row) => nameOf(row) !== name);
  fireEvent.click(other ?? document.body);
  expect(details()?.textContent).toContain(nameOf(other));
  await goTo();
  expect(details()?.textContent).toContain(name);
  const selected = rows().filter(
    (row) => row.getAttribute("aria-selected") === "true",
  );
  expect(selected.map(nameOf)).toEqual([name]);
});

test("a list subscribes with the scope discovery gives, and waits for it", async () => {
  const { fake, arrive } = withLateDiscovery();
  await openList(fake);
  expect(fake.streams("list_subscribe")).toEqual([]);
  act(arrive);
  await settle();
  expect(
    fake.streams("list_subscribe").map(({ request }) => request),
  ).toMatchObject([{ namespaced: true }]);
  expect(rows().length).toBeGreaterThan(0);
});

test("a kind the cluster does not serve says so instead of a list", async () => {
  const workbench = await openList();
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/example.com/v1/widgets");
  });
  await settle();
  expect(
    screen.getByText("The cluster does not serve widgets.example.com"),
  ).toBeDefined();
});

test("a list of a version discovery does not prefer subscribes with that resource's scope", async () => {
  const fake = viewing(createFake());
  const workbench = await openList(fake);
  const before = fake.streams("list_subscribe").length;
  act(() => {
    workbench.editors.open(
      "twigo://prod-eu/list/autoscaling/v1/horizontalpodautoscalers",
    );
  });
  await settle();
  expect(
    fake
      .streams("list_subscribe")
      .slice(before)
      .map(({ request }) => request),
  ).toMatchObject([
    {
      gvr: { group: "autoscaling", version: "v1" },
      namespaced: true,
    },
  ]);
});

test("a failed discovery shows its error instead of a list", async () => {
  const fake = viewing(createFake());
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({
      state: "failed",
      error: wire("server.unavailable", "discovery is not served"),
    });
    return null;
  });
  await openList(fake);
  const title = screen.getByText("Could not load pods");
  const state = title.parentElement ?? title;
  expect(within(state).getByText("discovery is not served")).toBeDefined();
  expect(screen.queryByRole("grid", { name: "Pods" })).toBeNull();
});

test("the details open the object once the selection rests on a row, not while it moves", async () => {
  const fake = viewing(createFake());
  await openList(fake);
  const opened = () => fake.streams("object_open");
  const [first] = rows();
  if (!first) throw new Error("no rows");
  fireEvent.click(first);
  focusGrid();
  for (let i = 0; i < 5; i++) {
    key("KeyJ");
    await act(() => vi.advanceTimersByTimeAsync(DWELL_MS / 3));
  }
  expect(opened()).toHaveLength(0);
  await settle();
  expect(opened()).toHaveLength(1);
  const shown = rows().find(
    (row) => row.getAttribute("aria-selected") === "true",
  );
  expect(opened()[0]?.request).toMatchObject({
    object: {
      namespaced: true,
      namespace: cellOf(shown, "Namespace"),
      name: nameOf(shown),
    },
  });
  expect(
    within(details() ?? document.body).getByRole("region", {
      name: "Metadata",
    }),
  ).toBeDefined();
});

test("opening the object from the details keeps the list in a tab of its own", async () => {
  const workbench = await openList();
  act(() => {
    workbench.editors.close("twigo://prod-eu/list/v1/pods");
  });
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods", { preview: true });
  });
  await settle();
  const [first] = rows();
  if (!first) throw new Error("no rows");
  fireEvent.click(first);
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Open in an editor" }));
  await settle();
  const views = screen.getByRole("tablist", { name: "Views of the object" });
  const tabs = screen
    .getAllByRole("tab")
    .filter((tab) => !views.contains(tab))
    .map((tab) => tab.textContent.trim());
  expect(tabs[1]).toBe("Pods");
  expect(tabs).toHaveLength(3);
  expect(workbench.editors.active).toMatch(
    /^twigo:\/\/prod-eu\/object\/\/v1\/pods\//,
  );
});

test.each([
  "the details' button",
  "a link in the details",
  "the context menu",
  "a double click",
  "⌘Enter",
])(
  "opening an object by %s from a preview list pins the list and puts the object in a tab of its own",
  async (way) => {
    const workbench = await openList();
    act(() => {
      workbench.editors.close("twigo://prod-eu/list/v1/pods");
    });
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/v1/pods", { preview: true });
    });
    await settle();
    const [row] = rows();
    if (!row) throw new Error("no rows");
    const name = nameOf(row);
    const tabs = () =>
      [...document.querySelectorAll<HTMLElement>(".twigo-tab-title")].map(
        (title) => [title.textContent.trim(), title.dataset.preview] as const,
      );
    expect(tabs()).toEqual([["Pods", "true"]]);
    if (way === "the context menu") {
      fireEvent.contextMenu(row);
      fireEvent.click(
        screen.getByRole("menuitem", { name: /^Open in Editor/ }),
      );
    } else if (way === "a double click") {
      doubleClick(row);
    } else if (way === "⌘Enter") {
      fireEvent.click(row);
      await settle();
      focusGrid();
      key("Enter", { metaKey: true });
    } else {
      fireEvent.click(row);
      await settle();
      fireEvent.click(
        way === "the details' button"
          ? screen.getByRole("button", { name: "Open in an editor" })
          : within(shown()).getByRole("button", { name: /^Deployment / }),
      );
    }
    await settle();
    expect(tabs()).toEqual([
      ["Pods", "false"],
      [way === "a link in the details" ? expect.any(String) : name, "false"],
    ]);
  },
);

test("the object's tab opens on the view the details show, and on its own while they are closed", async () => {
  const workbench = await openList();
  const view = (scope: HTMLElement) =>
    within(within(scope).getByRole("tablist", { name: "Views of the object" }));
  const page = () => screen.getByRole("region", { name: /^Pod / });
  const pageView = () =>
    view(page()).getByRole("tab", { selected: true }).textContent;
  const back = async () => {
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/v1/pods");
    });
    await settle();
  };
  const show = async (scope: HTMLElement, name: string) => {
    fireEvent.click(view(scope).getByRole("tab", { name }));
    await settle();
  };
  const row = () => {
    const [first] = rows();
    if (!first) throw new Error("no rows");
    return first;
  };
  fireEvent.click(row());
  await settle();
  await show(shown(), "YAML");
  fireEvent.click(screen.getByRole("button", { name: "Open in an editor" }));
  await settle();
  expect(pageView()).toBe("YAML");

  await back();
  await show(shown(), "Tree");
  doubleClick(row());
  await settle();
  expect(pageView()).toBe("Tree");

  await back();
  await show(shown(), "Events");
  focusGrid();
  key("Enter", { metaKey: true });
  await settle();
  expect(pageView()).toMatch(/^Events/);

  await show(page(), "YAML");
  await back();
  focusGrid();
  key("Escape");
  await settle();
  expect(details()).toBeNull();
  key("Enter", { metaKey: true });
  await settle();
  expect(pageView()).toBe("YAML");
});

test.each(["the row", "the details that the first docks over it"])(
  "a double click that docks the details, its second press on %s, opens the object's tab on its own view",
  async (where) => {
    const workbench = await openList();
    const views = (scope: HTMLElement) =>
      within(
        within(scope).getByRole("tablist", { name: "Views of the object" }),
      );
    const page = () => screen.getByRole("region", { name: /^Pod / });
    const [row] = rows();
    if (!row) throw new Error("no rows");
    doubleClick(row);
    await settle();
    fireEvent.click(views(page()).getByRole("tab", { name: "YAML" }));
    await settle();
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/v1/pods");
    });
    await settle();
    focusGrid();
    if (details()) key("Escape");
    await settle();
    expect(details()).toBeNull();

    const [again] = rows();
    if (!again) throw new Error("no rows");
    if (where === "the row") doubleClick(again);
    else {
      fireEvent.click(again, { detail: 1 });
      const over = shown().lastElementChild ?? shown();
      fireEvent.mouseDown(over, { detail: 2 });
      fireEvent.click(over, { detail: 2 });
      fireEvent.doubleClick(over, { detail: 2 });
    }
    await settle();
    expect(views(page()).getByRole("tab", { selected: true }).textContent).toBe(
      "YAML",
    );
  },
);

test("the context menu shows the key that opens a row's object", async () => {
  await openList();
  const [row] = rows();
  if (!row) throw new Error("no rows");
  fireEvent.contextMenu(row);
  expect(
    screen.getByRole("menuitem", { name: /^Open in Editor/ }).textContent,
  ).toContain("⌘↩");
});

test("⌘Enter in quick access opens the pick to the side and not the row of a list that is open", async () => {
  const workbench = await openList();
  const [row] = rows();
  if (!row) throw new Error("no rows");
  fireEvent.click(row);
  await settle();
  const open = vi.spyOn(workbench.editors, "open");
  act(() => {
    workbench.quickAccess.show(":deployments");
  });
  await settle(2);
  fireEvent.keyDown(screen.getByRole("combobox"), {
    code: "Enter",
    key: "Enter",
    metaKey: true,
  });
  await settle(2);
  expect(open).toHaveBeenCalledTimes(1);
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/apps/v1/deployments",
    {
      side: true,
    },
  );
});

test("opening a pod and then a Deployment from the details leaves both in tabs of their own", async () => {
  const workbench = await openList();
  const tabs = () =>
    [...document.querySelectorAll<HTMLElement>(".twigo-tab-title")].map(
      (title) => [title.textContent.trim(), title.dataset.preview] as const,
    );
  const [pod] = rows();
  if (!pod) throw new Error("no rows");
  fireEvent.click(pod);
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Open in an editor" }));
  await settle();
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/apps/v1/deployments");
  });
  await settle();
  const [deployment] = rows();
  if (!deployment) throw new Error("no rows");
  fireEvent.click(deployment);
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Open in an editor" }));
  await settle();
  const shown = tabs();
  expect(shown.map(([title]) => title)).toEqual(
    expect.arrayContaining([nameOf(pod), nameOf(deployment)]),
  );
  expect(
    shown.filter(([title]) =>
      [nameOf(pod), nameOf(deployment)].includes(title),
    ),
  ).toEqual([
    [nameOf(pod), "false"],
    [nameOf(deployment), "false"],
  ]);
});

test("a double click on a row opens its object in a tab of its own, keeps the list and its details, and the next one adds a tab", async () => {
  const workbench = await openList();
  const tabs = () =>
    [...document.querySelectorAll<HTMLElement>(".twigo-tab-title")].map(
      (title) => [title.textContent.trim(), title.dataset.preview] as const,
    );
  const [first, second] = rows();
  if (!first || !second) throw new Error("no rows");
  const [podOne, podTwo] = [nameOf(first), nameOf(second)];
  doubleClick(first);
  await settle();
  expect(workbench.editors.active).toMatch(
    new RegExp(`^twigo://prod-eu/object//v1/pods/.*/${podOne}$`),
  );
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  const [again, other] = rows();
  if (!again || !other) throw new Error("no rows");
  expect(details()).not.toBeNull();
  doubleClick(other);
  await settle();
  expect(tabs()).toEqual([
    ["Pods", "false"],
    [podOne, "false"],
    [podTwo, "false"],
  ]);
});

test("a double click whose first press docks the details under the second opens the row's object, and a later one there does not", async () => {
  const workbench = await openList();
  const [first] = rows();
  if (!first) throw new Error("no rows");
  const name = nameOf(first);
  const press = (target: Element, detail: number) => {
    const taken = !fireEvent.mouseDown(target, { detail });
    fireEvent.click(target, { detail });
    return taken;
  };
  const over = () => shown().lastElementChild ?? shown();
  press(first, 1);
  // What takes the press lies over all else in them, and has nothing in it.
  expect(over().childNodes).toHaveLength(0);
  expect(press(over(), 2)).toBe(true);
  fireEvent.doubleClick(over(), { detail: 2 });
  await settle();
  const object = expect.stringMatching(
    new RegExp(`^twigo://prod-eu/object//v1/pods/.*/${name}$`),
  ) as unknown;
  expect(workbench.editors.active).toEqual(object);

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  const list = workbench.editors.active;
  key("Escape");
  await settle();
  expect(details()).toBeNull();
  const [again] = rows();
  if (!again) throw new Error("no rows");
  press(again, 1);
  act(() => {
    vi.advanceTimersByTime(500);
  });
  expect(over().childNodes).not.toHaveLength(0);
  press(over(), 1);
  press(over(), 2);
  fireEvent.doubleClick(over(), { detail: 2 });
  await settle();
  expect(workbench.editors.active).toBe(list);
});

test("the details say why the object cannot open, over the row's cells", async () => {
  const fake = viewing(createFake());
  fake.reject(
    "object_open",
    new Error("Command object_open not allowed by ACL"),
  );
  await openList(fake);
  const [first] = rows();
  if (!first) throw new Error("no rows");
  fireEvent.click(first);
  await settle();
  expect(details()?.textContent).toContain(
    "Command object_open not allowed by ACL",
  );
  expect(details()?.textContent).toContain("Ready");
});

test("the details show the document of the row the selection rests on", async () => {
  await openList();
  const [first, second] = rows();
  if (!first || !second) throw new Error("no rows");
  fireEvent.click(first);
  await settle();
  const region = () =>
    within(details() ?? document.body).getByRole("region", {
      name: "Metadata",
    });
  const metadata = () => region().textContent;
  fireEvent.click(within(region()).getByRole("button", { expanded: false }));
  expect(metadata()).toContain(nameOf(first));
  focusGrid();
  key("KeyJ");
  await settle();
  expect(metadata()).toContain(nameOf(second));
  expect(metadata()).not.toContain(nameOf(first));
});

const markBar = () =>
  screen
    .queryAllByRole("toolbar")
    .find((bar) => bar.textContent.includes("marked")) ?? null;
const isMarked = (row: HTMLElement | undefined) =>
  row?.querySelector("[role=checkbox]")?.getAttribute("aria-checked");

test("a press on the bar of marked rows keeps the list's keys, since nothing there takes the focus but the list's own element", async () => {
  const workbench = await openList();
  fireEvent.click(
    within(rows()[0] ?? document.body).getByRole("checkbox", {
      name: "Mark row",
    }),
  );
  await settle(1);
  click(within(markBar() ?? document.body).getByText(/marked/));
  expect(workbench.keys.lookup(document.activeElement)("listMarked")).toBe(
    true,
  );
});

test("the list keeps free room after its last row while the marks bar floats over its foot", async () => {
  await openList();
  const body = () => rows()[0]?.parentElement?.style.height ?? "";
  const bare = Number.parseInt(body(), 10);
  const box = () =>
    within(rows()[0] ?? document.body).getByRole("checkbox", {
      name: /^(Mark|Unmark) row$/,
    });
  fireEvent.click(box());
  await settle(1);
  expect(body()).toBe(`${String(bare + 52)}px`);
  fireEvent.click(box());
  await settle(1);
  expect(body()).toBe(`${String(bare)}px`);
});

test("a row's box marks it, x marks the cursor's row, shift+down marks while moving, and Copy Names copies their names sorted", async () => {
  const writeText = clipboard();
  await openList();
  expect(markBar()).toBeNull();
  const fourth = rows()[3];
  fireEvent.click(
    within(fourth ?? document.body).getByRole("checkbox", { name: "Mark row" }),
  );
  await settle(1);
  expect(markBar()?.textContent).toContain("1 marked");

  focusGrid();
  key("KeyJ");
  await settle(2);
  key("KeyX");
  await settle(1);
  expect(markBar()?.textContent).toContain("2 marked");

  key("ArrowDown", { shiftKey: true });
  await settle(2);
  expect(rows().slice(0, 4).map(isMarked)).toEqual([
    "true",
    "true",
    "false",
    "true",
  ]);
  expect(markBar()?.textContent).toContain("3 marked");

  const marked = [fourth, rows()[0], rows()[1]].map(nameOf);
  expect(marked.filter((name) => name === "")).toEqual([]);
  fireEvent.click(
    within(markBar() ?? document.body).getByRole("button", {
      name: /^Copy Names/,
    }),
  );
  await settle(1);
  expect(writeText).toHaveBeenCalledWith([...marked].sort().join("\n"));
  expect([...marked].sort()).not.toEqual(marked);
});

test("a change of the list's text, health or namespaces clears its marks, its space coming back does not", async () => {
  const fake = viewing(createFake());
  fake.contexts(context("staging"));
  const workbench = await openList(fake);
  const mark = async () => {
    fireEvent.click(
      within(rows()[0] ?? document.body).getByRole("checkbox", {
        name: "Mark row",
      }),
    );
    await settle(1);
    expect(markBar()?.textContent).toContain("1 marked");
  };
  await mark();
  for (const space of ["staging", "prod-eu"]) {
    act(() => {
      workbench.spaces.select(space);
    });
    await settle();
  }
  expect(markBar()?.textContent).toContain("1 marked");

  fireEvent.change(filterField(), { target: { value: "api" } });
  await settle();
  expect(markBar()).toBeNull();

  await mark();
  fireEvent.click(health("Failing"));
  await settle();
  expect(markBar()).toBeNull();

  await mark();
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth"],
    }));
  });
  await settle();
  expect(markBar()).toBeNull();
});

test("Escape closes the details first, then clears the marks", async () => {
  await openList();
  const [first, second] = rows();
  if (!first || !second) throw new Error("no rows");
  fireEvent.click(within(second).getByRole("checkbox", { name: "Mark row" }));
  fireEvent.click(first);
  await settle(1);
  expect(details()).not.toBeNull();
  expect(markBar()?.textContent).toContain("1 marked");
  focusGrid();
  key("Escape");
  await settle(1);
  expect(details()).toBeNull();
  expect(markBar()?.textContent).toContain("1 marked");
  key("Escape");
  await settle(1);
  expect(markBar()).toBeNull();
  expect(isMarked(rows()[1])).toBe("false");
});

const pinButton = (label: string) =>
  screen.getByRole("button", { name: label });
const pins = (workbench: Workbench) => {
  const { result, unmount } = renderPlaces(workbench, "kube.pinned");
  const places = result.current.groups.flatMap((group) => group.places);
  unmount();
  return places;
};

test("a cluster-scoped list keeps its marks as the namespace scope changes", async () => {
  const workbench = await openList(undefined, "twigo://prod-eu/list/v1/nodes");
  const before = rows().map(nameOf);
  fireEvent.click(
    within(rows()[0] ?? document.body).getByRole("checkbox", {
      name: "Mark row",
    }),
  );
  await settle(1);
  expect(markBar()?.textContent).toContain("1 marked");
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth"],
    }));
  });
  await settle();
  expect(rows().map(nameOf)).toEqual(before);
  expect(markBar()?.textContent).toContain("1 marked");
});

test("the pin keeps the list with its namespaces, text and health, opens it so, and unpins on a second press", async () => {
  const fake = serving(createFake());
  const workbench = await openList(fake);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth", "payments"],
    }));
  });
  await settle();
  fireEvent.click(health("Failing"));
  fireEvent.change(filterField(), { target: { value: "api" } });
  await settle();
  expect(pins(workbench)).toEqual([]);
  fireEvent.click(pinButton("Pin to the side bar"));
  await settle(1);

  const [pinned] = pins(workbench);
  expect(pinned?.label).toBe("Pods");
  expect(pinned?.detail).toMatch(/^Failing · auth, payments · “api”/);
  act(() => {
    workbench.editors.open(pinned?.uri ?? "");
  });
  await settle();
  const uri = workbench.editors.active ?? "";
  expect(parseListUri(uri)).toEqual({
    space: "prod-eu",
    gvr: PODS,
    namespaces: ["auth", "payments"],
    text: "api",
    health: "error",
  });
  expect(health("Failing").getAttribute("aria-pressed")).toBe("true");
  expect(filterField()).toHaveProperty("value", "api");
  expect(fake.stream("list_subscribe").request).toMatchObject({
    namespaces: ["auth", "payments"],
    text: "api",
  });
  expect(viewed(fake)?.values).toEqual({
    column: "Health",
    values: ["failing"],
  });

  fireEvent.click(pinButton("Unpin from the side bar"));
  await settle(1);
  expect(pins(workbench)).toEqual([]);
  expect(pinButton("Pin to the side bar")).toBeTruthy();
});

test("a list opens with the text and health of its URI, and keeps what is picked in it while it stays open", async () => {
  const uri = "twigo://prod-eu/list/v1/pods?q=api&h=error";
  const workbench = await openList(undefined, uri);
  fireEvent.click(pinButton("Pin to the side bar"));
  await settle(1);
  fireEvent.click(health("All"));
  fireEvent.change(filterField(), { target: { value: "web" } });
  await settle();
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/nodes", { preview: false });
  });
  await settle();
  act(() => {
    workbench.editors.open(uri);
  });
  await settle();
  expect(health("All").getAttribute("aria-pressed")).toBe("true");
  expect(filterField()).toHaveProperty("value", "web");

  act(() => {
    workbench.editors.close(uri);
  });
  await settle();
  const [again] = pins(workbench);
  act(() => {
    workbench.editors.open(again?.uri ?? "");
  });
  await settle();
  expect(workbench.editors.active).toBe(uri);
  expect(health("Failing").getAttribute("aria-pressed")).toBe("true");
  expect(filterField()).toHaveProperty("value", "api");
  expect(pinButton("Unpin from the side bar")).toBeTruthy();
});

test("a mistyped regex says what is wrong under the field, the rows stay as the last text left them, a sort still sorts them, and a pin keeps that text", async () => {
  const fake = viewing(createFake());
  fake.reply("list_set_view", ({ id, view, text }) => {
    if (text === "/(/")
      throw new IpcError(
        "filter.invalid-regex",
        "the filter /(/ is no regex: regex parse error:\nerror: unclosed group",
      );
    queueMicrotask(() => {
      fake
        .streams("list_subscribe")
        .find((each) => each.id === id)
        ?.push(listBatch({ view, total: rows().length }));
    });
    return null;
  });
  const workbench = await openList(fake);
  fireEvent.change(filterField(), { target: { value: "/(" } });
  await settle();
  const before = rows().map(nameOf);
  fireEvent.change(filterField(), { target: { value: "/(/" } });
  await settle();
  expect(filterField().getAttribute("aria-invalid")).toBe("true");
  expect(
    document.getElementById(
      filterField().getAttribute("aria-describedby") ?? "",
    )?.textContent,
  ).toContain("unclosed group");
  expect(
    screen.getAllByRole("status").map((said) => said.textContent),
  ).toContainEqual(expect.stringContaining("unclosed group"));
  expect(rows().map(nameOf)).toEqual(before);
  fireEvent.click(
    within(screen.getByRole("columnheader", { name: "Age" })).getByRole(
      "button",
    ),
  );
  await settle();
  expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
    text: "/(",
    sort: { column: "Age" },
  });
  expect(filterField().getAttribute("aria-invalid")).toBe("true");
  fireEvent.click(pinButton("Pin to the side bar"));
  await settle();
  expect(pins(workbench)[0]?.uri).toContain("q=%2F%28");
  expect(pins(workbench)[0]?.uri).not.toContain("q=%2F%28%2F");
  fireEvent.change(filterField(), { target: { value: "" } });
  await settle();
  expect(filterField().getAttribute("aria-invalid")).toBeNull();
});

test("under StrictMode a list keeps what is picked in it as its space comes back, and takes its URI's once closed", async () => {
  const uri = "twigo://prod-eu/list/v1/pods?h=error";
  configure({ reactStrictMode: true });
  try {
    const fake = viewing(createFake());
    fake.contexts(context("staging"));
    const workbench = await openList(fake, uri);
    fireEvent.click(health("All"));
    fireEvent.change(filterField(), { target: { value: "api" } });
    await settle();
    for (const space of ["staging", "prod-eu"]) {
      act(() => {
        workbench.spaces.select(space);
      });
      await settle();
    }
    expect(health("All").getAttribute("aria-pressed")).toBe("true");
    expect(filterField()).toHaveProperty("value", "api");

    act(() => {
      workbench.editors.close(uri);
    });
    await settle();
    act(() => {
      workbench.editors.open(uri);
    });
    await settle();
    expect(health("Failing").getAttribute("aria-pressed")).toBe("true");
    expect(filterField()).toHaveProperty("value", "");
  } finally {
    configure({ reactStrictMode: false });
  }
});

const PODS_URI = "twigo://prod-eu/list/v1/pods";
const NAME_AND_STATUS = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
  { name: "Health", kind: "health", priority: 1 },
] as const;
const podsBatch = (crashing: number, first = false) =>
  listBatch({
    total: 3 + crashing,
    columns: first ? [...NAME_AND_STATUS] : null,
    window: first ? { start: 0, items: ["a", "b", "c"] } : null,
    runs: first ? [rowRun(3)] : null,
    upserts: first
      ? ["a", "b", "c"].map((id) => row(id, [id, "Running", "healthy"]))
      : [],
    counts: [
      { value: "healthy", count: 3 },
      ...(crashing > 0 ? [{ value: "failing", count: crashing }] : []),
    ],
  });

async function podsList() {
  const fake = createFake();
  const workbench = await openList(fake, PODS_URI);
  const list = fake.stream("list_subscribe");
  const send = async (crashing: number, first = false) => {
    act(() => {
      list.push(podsBatch(crashing, first));
    });
    await settle();
  };
  await send(0, true);
  return { workbench, send };
}

test("the side bar's row of a kind follows its open list while a maximized panel covers it", async () => {
  const { workbench, send } = await podsList();
  act(() => {
    workbench.sideBar.show(true);
  });
  await act(() => vi.advanceTimersByTimeAsync(1100));
  const row = () =>
    screen
      .getAllByRole("treeitem")
      .find(({ textContent }) => textContent.startsWith("Pods"))?.textContent;
  expect(row()).toMatch(/^Pods\D*3$/);

  act(() => {
    workbench.spaces.setPanel(workbench.spaces.active?.id ?? "", {
      visible: true,
      maximized: true,
    });
  });
  await settle();
  await send(0);
  await send(4);
  expect(workbench.editors.active).toBe(PODS_URI);
  expect(row()).toMatch(/^Pods\D*4 failing 7$/);
});
