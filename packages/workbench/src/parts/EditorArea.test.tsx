import { useState } from "react";
import {
  act,
  cleanup,
  createEvent,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { House } from "lucide-react";
import type {
  IDockviewPanelHeaderProps,
  SerializedDockview,
} from "dockview-react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { context, createFake, space } from "@twigo/protocol/testing";
import { Changes } from "../changes";
import type { SessionState } from "../editors/registry";
import { useActionRoom } from "../react";
import { testWorkbench, threeSpaces } from "../fake";
import type { Workbench } from "../services";
import { inWorkbench, nameOf, stripOf, tabOf, tabsIn } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { STRIP } from "./dockTop";
import { EditorTab } from "./EditorArea";
import {
  PERMANENT_TAB,
  STRIP_LEAVES,
  stripKept,
  TAB_MAX,
  TITLE_FLOOR,
} from "./strip";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const BROKEN = {
  grid: {
    root: {
      type: "branch",
      data: [
        {
          type: "leaf",
          data: {
            id: "1",
            views: ["twigo://prod-eu/note/a"],
            activeView: "twigo://prod-eu/note/a",
          },
          size: 100,
        },
      ],
      size: 100,
    },
    width: 100,
    height: 100,
    orientation: "HORIZONTAL",
  },
  panels: {
    "twigo://prod-eu/note/a": { id: "twigo://prod-eu/note/a", view: {} },
  },
} as unknown as SerializedDockview;

test("a saved layout that does not load is reported and leaves an empty area that works", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const workbench = await testWorkbench(createFake());
  const report = vi.spyOn(workbench, "report");
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    editors: BROKEN,
  }));
  render(<WorkbenchView workbench={workbench} />);
  expect(report).toHaveBeenCalledOnce();
  expect(document.querySelectorAll(".dv-tab")).toHaveLength(0);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/b");
  });
  expect(
    [...document.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
  ).toEqual(["b"]);
  expect(screen.getByText("body of twigo://prod-eu/note/b")).toBeTruthy();
});

const GRID = {
  root: {
    type: "branch",
    data: [
      {
        type: "leaf",
        data: {
          id: "1",
          views: ["twigo://prod-eu/note/a"],
          activeView: "twigo://prod-eu/note/a",
        },
        size: 100,
      },
    ],
    size: 100,
  },
  width: 100,
  height: 100,
  orientation: "HORIZONTAL",
};

test.each([
  ["a grid that is no object", { grid: 3, panels: {} }],
  [
    "a leaf whose views are no list",
    {
      grid: {
        ...GRID,
        root: {
          ...GRID.root,
          data: [
            {
              type: "leaf",
              data: { id: "1", views: "twigo://prod-eu/note/a" },
            },
          ],
        },
      },
      panels: {},
    },
  ],
  [
    "an orientation it has none of",
    { grid: { ...GRID, orientation: "DIAGONAL" }, panels: {} },
  ],
  ["panels that are no record", { grid: GRID, panels: [] }],
  [
    "a panel with no id",
    { grid: GRID, panels: { "twigo://prod-eu/note/a": { title: "a" } } },
  ],
])(
  "a stored layout with %s is left out, and the space opens on the default area",
  async (_, layout) => {
    const fake = createFake();
    fake.reply("diagnostics_log", null);
    fake.reply("state_load", {
      app: {},
      spaces: {
        "prod-eu": { editors: JSON.stringify({ version: 1, value: layout }) },
      },
    });
    const workbench = await testWorkbench(fake);
    const report = vi.spyOn(workbench, "report");
    workbench.editors.register({
      kind: "note",
      title: nameOf,
      component: ({ uri }) => <p>body of {uri}</p>,
    });
    expect(workbench.spaces.state("prod-eu").editors).toBeUndefined();
    render(<WorkbenchView workbench={workbench} />);
    expect(report).not.toHaveBeenCalled();
    expect(document.querySelectorAll(".dv-tab")).toHaveLength(0);
    act(() => {
      workbench.editors.open("twigo://prod-eu/note/b");
    });
    expect(
      [...document.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
    ).toEqual(["b"]);
  },
);

test("a stored layout of either area that does not read is logged once each, however often the space's state is read, and a space with none stored logs nothing", async () => {
  const fake = threeSpaces();
  fake.reply("diagnostics_log", null);
  const unreadable = JSON.stringify({ version: 1, value: { grid: 3 } });
  fake.reply("state_load", {
    app: {},
    spaces: { "prod-eu": { editors: unreadable, panelEditors: unreadable } },
  });
  const workbench = await testWorkbench(fake);
  for (const space of ["prod-eu", "prod-eu", "staging"]) {
    workbench.spaces.state(space);
  }
  expect(fake.requests("diagnostics_log")).toEqual(
    ["editors", "panelEditors"].map((key) => ({
      level: "warn",
      message: `left out a saved layout that does not read (${key})`,
      stack: null,
      source: "layout",
    })),
  );
});

test.each(["stale", "note://b"])(
  "a saved editor whose address is %s, which does not parse, is left out of the restored layout and of what the space keeps, and the log is told",
  async (stale) => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const fake = createFake();
    fake.reply("diagnostics_log", null);
    const workbench = await testWorkbench(fake);
    workbench.editors.register({
      kind: "note",
      title: nameOf,
      component: ({ uri }) => <p>body of {uri}</p>,
      actions: () => <p>note actions</p>,
    });
    const first = render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open("twigo://prod-eu/note/a", { preview: false });
      workbench.editors.open("twigo://prod-eu/note/b", { preview: false });
    });
    first.unmount();
    const saved = JSON.parse(
      JSON.stringify(workbench.spaces.state("prod-eu").editors)
        .split("twigo://prod-eu/note/b")
        .join(stale),
    ) as SerializedDockview;
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      editors: saved,
    }));
    render(<WorkbenchView workbench={workbench} />);
    expect(screen.queryByText("Editor area crashed")).toBeNull();
    expect(
      [...document.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
    ).toEqual(["a"]);
    expect(screen.getByText("body of twigo://prod-eu/note/a")).toBeTruthy();
    expect(screen.getByText("note actions")).toBeTruthy();
    expect(
      JSON.stringify(workbench.spaces.state("prod-eu").editors),
    ).not.toContain(stale);
    expect(fake.requests("diagnostics_log")).toEqual([
      {
        level: "warn",
        message: "left out a saved editor whose URI does not parse",
        stack: null,
        source: "layout",
      },
    ]);
  },
);

test("a tab whose title ends in what tells tabs apart cuts it in the middle past the floor, unless the middle measures 2em or less, and keeps the last part of its name, any other title is left whole for the end to cut", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    titleEndTells: true,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  workbench.editors.register({
    kind: "list",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/auth-api-1tvckat-tszk7", {
      preview: false,
    });
    workbench.editors.open("twigo://prod-eu/note/auth-api-1tv-tszk7", {
      preview: false,
    });
    workbench.editors.open(
      "twigo://prod-eu/list/validating-webhook-configurations",
      {
        preview: false,
      },
    );
    workbench.editors.open("twigo://prod-eu/note/pods", { preview: false });
  });
  const title = (text: string) => {
    const found = [...document.querySelectorAll(".dv-tab [data-preview]")].find(
      (each) => each.textContent === text,
    );
    if (!found) throw new Error(`no tab titled ${text}`);
    return found;
  };
  const parts = (text: string) =>
    [...(title(text).firstElementChild?.children ?? [])].map(
      (part) => part.textContent,
    );

  const cut = parts("auth-api-1tvckat-tszk7");
  expect(cut).toEqual(["auth-api-1t", "vckat-", "tszk7"]);
  expect((cut[0] ?? "").length + (cut[2] ?? "").length).toBe(TITLE_FLOOR);
  expect(parts("auth-api-1tv-tszk7")).toEqual([]);
  expect(parts("pods")).toEqual([]);
  expect(title("validating-webhook-configurations").children).toHaveLength(0);
});

test("a tab says the namespaces its editor owns after its title, in its name too, cut in the middle past the floor, and follows them as the editor's scope changes", async () => {
  const workbench = await testWorkbench(createFake());
  const changes = new Changes();
  let owned: readonly string[] | undefined;
  workbench.editors.register({
    kind: "list",
    title: nameOf,
    scope: () => owned,
    scopeChanges: changes,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  const PODS = "twigo://prod-eu/list/pods";
  act(() => {
    workbench.editors.open(PODS);
  });
  const shows = (namespaces: readonly string[] | undefined) => {
    act(() => {
      owned = namespaces;
      changes.emit();
    });
    const tab = tabOf(PODS);
    const name = tab.getAttribute("aria-label");
    expect(tab.querySelector(".twigo-tab-title")?.textContent).toBe(name);
    return {
      name,
      cut: [...(tab.querySelector(".grid")?.children ?? [])].map(
        (part) => part.textContent,
      ),
    };
  };
  expect(shows(undefined)).toEqual({ name: "pods", cut: [] });
  expect(shows(["auth"])).toEqual({ name: "pods · auth", cut: [] });
  expect(shows(["payments", "checkout-staging"])).toEqual({
    name: "pods · payments, checkout-staging",
    cut: ["pods · pa", "yments, checkout-", "staging"],
  });
  expect(workbench.editors.title(PODS)).toBe("pods");
  expect(shows(undefined)).toEqual({ name: "pods", cut: [] });
});

test("a session's tab says how the session stands: nothing while it runs, a pulse while it connects, ended after its title, an error dot once it failed, each in its name too, and it follows the session", async () => {
  const workbench = await testWorkbench(createFake());
  const states = new Map<string, SessionState>([
    ["run", "running"],
    ["connect", "connecting"],
    ["end", "ended"],
    ["fail", "failed"],
  ]);
  const changes = new Changes();
  workbench.editors.register({
    kind: "job",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
    session: { changes, state: (uri) => states.get(nameOf(new URL(uri))) },
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    for (const host of states.keys()) {
      workbench.editors.open(`twigo://prod-eu/job/${host}`, { preview: false });
    }
  });
  const tab = (host: string) => {
    const found = [...document.querySelectorAll(".dv-tab")].find((each) =>
      each.getAttribute("data-tab-panel-id")?.endsWith(host),
    );
    if (!found) throw new Error(`no tab of ${host}`);
    return found;
  };
  const dot = (host: string) => tab(host).querySelector("[role=img]");
  const stated = (host: string) =>
    tab(host).querySelector<HTMLElement>("[data-session]")?.dataset.session;

  const named = (host: string) => tab(host).getAttribute("aria-label");

  expect(stated("run")).toBe("running");
  expect(tab("run").textContent).toBe("run");
  expect(dot("run")).toBeNull();

  expect(dot("connect")?.getAttribute("aria-label")).toBe("Connecting");
  expect(dot("connect")?.className).toContain("animate-pulse");

  expect(tab("end").textContent).toBe("end ended");
  expect(dot("end")).toBeNull();
  expect(stated("end")).toBe("ended");

  expect(dot("fail")?.getAttribute("aria-label")).toBe("Failed");
  expect(dot("fail")?.className).toContain("bg-error");
  expect(dot("fail")?.className).not.toContain("animate-pulse");
  expect(tab("fail").textContent.trim()).toBe("fail");

  expect(["run", "connect", "end", "fail"].map(named)).toEqual([
    "run",
    "connect Connecting",
    "end ended",
    "fail Failed",
  ]);

  const after = (host: string) =>
    tab(host).querySelector("[data-preview]")?.nextElementSibling;
  expect(after("end")?.textContent).toBe("ended");
  expect(after("connect")).toBe(dot("connect"));
  expect(after("fail")).toBe(dot("fail"));
  expect(after("run")?.getAttribute("role")).toBe("button");

  states.set("connect", "running");
  states.set("run", "ended");
  act(() => {
    changes.emit();
  });
  expect(dot("connect")).toBeNull();
  expect(tab("run").textContent).toBe("run ended");
  expect(named("connect")).toBe("connect");
  expect(named("run")).toBe("run ended");

  await act(() =>
    workbench.commands.execute(
      "workbench.action.moveEditorToRightGroup",
      workbench.keys.lookup(null),
    ),
  );
  expect(named("fail")).toBe("fail Failed");
});

test("an empty editor area shows the first watermark whose when holds, else its key hints", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  expect(screen.getByText("Go to resource")).toBeTruthy();
  act(() => {
    workbench.views.registerWatermark({
      id: "test.several",
      when: "space.multiContext",
      component: () => <p>several contexts</p>,
    });
    workbench.views.registerWatermark({
      id: "test.home",
      component: ({ space }) => <p>home of {space}</p>,
    });
    workbench.views.registerWatermark({
      id: "test.later",
      component: () => <p>registered later</p>,
    });
  });
  expect(screen.getByText("home of prod-eu")).toBeTruthy();
  expect(screen.queryByText("several contexts")).toBeNull();
  expect(screen.queryByText("registered later")).toBeNull();
  expect(screen.queryByText("Go to resource")).toBeNull();

  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  expect(screen.queryByText("home of prod-eu")).toBeNull();
  act(() => {
    workbench.editors.close("twigo://prod-eu/note/a");
  });
  expect(screen.getByText("home of prod-eu")).toBeTruthy();
});

function Room() {
  const { room, most, end } = useActionRoom();
  return (
    <p>
      room {String(room)}, at most {most}, before {end}
    </p>
  );
}

function fakeResizes() {
  const observers = new Map<ResizeObserverCallback, Set<Element>>();
  const unobserved = globalThis.ResizeObserver;
  globalThis.ResizeObserver = class {
    readonly #targets = new Set<Element>();
    constructor(report: ResizeObserverCallback) {
      observers.set(report, this.#targets);
    }
    observe(target: Element) {
      this.#targets.add(target);
    }
    unobserve(target: Element) {
      this.#targets.delete(target);
    }
    disconnect() {
      this.#targets.clear();
    }
  };
  return {
    report(width: number) {
      act(() => {
        for (const [report, targets] of observers) {
          const entries = [...targets].map(
            (target) =>
              ({
                target,
                contentRect: new DOMRectReadOnly(0, 0, width, 600),
              }) as unknown as ResizeObserverEntry,
          );
          if (entries.length > 0) report(entries, {} as ResizeObserver);
        }
      });
    },
    restore() {
      globalThis.ResizeObserver = unobserved;
    },
  };
}

/** Gives a strip, its tabs, what it starts with and what stands after its actions the widths that a test says, which it may change. */
function laidOut(sizes: {
  strip: number;
  tabs: (uri: string) => number;
  start?: number;
  end?: number;
}) {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this.matches(STRIP) ? sizes.strip : 0;
    },
  });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      const { tabPanelId } = this.dataset;
      if (tabPanelId !== undefined) return sizes.tabs(tabPanelId);
      if (this.textContent === "") return 0;
      if (this.matches(".dv-pre-actions-container")) return sizes.start ?? 0;
      return this.matches(".dv-right-actions-container div > :last-child")
        ? (sizes.end ?? 0)
        : 0;
    },
  });
  return () => {
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
  };
}

async function withRooms() {
  const workbench = await testWorkbench(createFake());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
    actions: Room,
  });
  return workbench;
}

test("a group's actions get the strip's width less its tabs, the space before and between them, the overflow button, the room to drag the window by and the space after them, as the tabs come and go and the strip resizes, and at most what the tab in front leaves", async () => {
  const resizes = fakeResizes();
  const sizes = {
    strip: 900,
    tabs: (uri: string) => (uri.endsWith("/a") ? 120 : 220),
  };
  const restore = laidOut(sizes);
  try {
    const workbench = await withRooms();
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open(A, { preview: false });
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 702, at most 702, before 0")).toBeTruthy();

    act(() => {
      workbench.editors.open(B, { preview: false });
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 480, at most 602, before 0")).toBeTruthy();

    sizes.strip = 700;
    resizes.report(700);
    expect(screen.getByText("room 280, at most 402, before 0")).toBeTruthy();

    act(() => {
      workbench.editors.close(B);
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 502, at most 502, before 0")).toBeTruthy();
  } finally {
    resizes.restore();
    restore();
  }
});

test("what the window's top row starts and ends with takes its width from the actions between them, and a strip under another has neither, nor room to drag the window by", async () => {
  const restore = laidOut({ strip: 900, tabs: () => 120, start: 300, end: 60 });
  try {
    const workbench = await withRooms();
    workbench.sideBar.show(false);
    workbench.waits.register({
      order: 1,
      changes: [],
      waits: () => [{ id: "a", icon: House, text: "An agent asks" }],
    });
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open(A, { preview: false });
      workbench.editors.open(B, { preview: false });
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 212, at most 334, before 68")).toBeTruthy();

    await act(() =>
      workbench.commands.execute(
        "workbench.action.moveEditorToBelowGroup",
        workbench.keys.lookup(null),
      ),
    );
    expect(screen.getByText("room 334, at most 334, before 68")).toBeTruthy();
    expect(screen.getByText("room 742, at most 742, before 0")).toBeTruthy();
  } finally {
    restore();
  }
});

test("as the side bar goes and comes the window's top row takes the room it leaves in the same render, before a resize is reported", async () => {
  const sizes = { strip: 0, tabs: () => 120, start: 0 };
  const restore = laidOut(sizes);
  const workbench = await withRooms();
  const place = {
    offsetParent: () => document.body,
    clientHeight: () => 600,
    clientWidth(this: HTMLElement) {
      if (!this.matches(STRIP)) return workbench.sideBar.shown ? 900 : 1156;
      const grid = this.closest<HTMLElement>(".dv-grid-view");
      return parseFloat(grid?.style.width ?? "");
    },
  };
  for (const [name, get] of Object.entries(place)) {
    Object.defineProperty(HTMLElement.prototype, name, {
      configurable: true,
      get,
    });
  }
  try {
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open(A, { preview: false });
    });
    const shows = async (shown: boolean) => {
      sizes.start = shown ? 0 : 300;
      act(() => {
        workbench.sideBar.show(shown);
      });
      await act(() => Promise.resolve());
      return screen.getByText(/^room/).textContent;
    };
    expect(await shows(false)).toBe("room 658, at most 658, before 0");
    expect(await shows(true)).toBe("room 702, at most 702, before 0");
  } finally {
    restore();
    for (const name of Object.keys(place)) {
      Reflect.deleteProperty(HTMLElement.prototype, name);
    }
  }
});

test("a strip at the window's top holds the room to drag the window by against its tabs while a list with its actions fits beside it, and gives it to them where it is narrower or under another", async () => {
  const resizes = fakeResizes();
  const sizes = {
    strip: STRIP_LEAVES + 100,
    tabs: () => 900,
    start: 100,
  };
  const restore = laidOut(sizes);
  try {
    const workbench = await withRooms();
    workbench.sideBar.show(false);
    const { container } = render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open(A, { preview: false });
      workbench.editors.open(B, { preview: false });
    });
    await act(() => Promise.resolve());
    const rooms = () =>
      [
        ...container.querySelectorAll<HTMLElement>(
          `.twigo-dockview:not(.twigo-panel) ${STRIP}`,
        ),
      ].map((strip) => strip.style.getPropertyValue("--twigo-drag-room"));
    expect(rooms()).toEqual(["40px"]);

    sizes.strip -= 1;
    resizes.report(sizes.strip);
    expect(rooms()).toEqual(["0px"]);

    sizes.strip += 1;
    resizes.report(sizes.strip);
    expect(rooms()).toEqual(["40px"]);

    await act(() =>
      workbench.commands.execute(
        "workbench.action.moveEditorToBelowGroup",
        workbench.keys.lookup(null),
      ),
    );
    expect(rooms().sort()).toEqual(["0px", "40px"]);
  } finally {
    resizes.restore();
    restore();
  }
});

test("a strip as wide as what it keeps besides its actions, and a stage of theirs, leaves them that stage beside the permanent editor's tab and an active tab at its widest", async () => {
  const restore = laidOut({
    strip: stripKept(true) + 300,
    tabs: (uri) => (uri === HOME ? PERMANENT_TAB : TAB_MAX),
  });
  try {
    const workbench = await withRooms();
    withHome(workbench);
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open(A, { preview: false });
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 300, at most 300, before 0")).toBeTruthy();
    act(() => {
      workbench.editors.open(B, { preview: false });
    });
    await act(() => Promise.resolve());
    expect(screen.getByText("room 78, at most 300, before 0")).toBeTruthy();
  } finally {
    restore();
  }
});

function OwnState({ uri }: { uri: string }) {
  const [first] = useState(uri);
  return <p>actions of {first}</p>;
}

test("a group's actions belong to the editor they are for: another editor of the group gets them anew", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
    actions: OwnState,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a", { preview: false });
  });
  await act(() => Promise.resolve());
  expect(screen.getByText("actions of twigo://prod-eu/note/a")).toBeTruthy();
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/b", { preview: false });
  });
  await act(() => Promise.resolve());
  expect(screen.getByText("actions of twigo://prod-eu/note/b")).toBeTruthy();
  expect(screen.queryByText("actions of twigo://prod-eu/note/a")).toBeNull();
});

test("each measure brings the active tab back into view by the tab list's own scroll, and scrolls nothing else", async () => {
  const resizes = fakeResizes();
  const into = vi.spyOn(Element.prototype, "scrollIntoView");
  const left: Record<string, number> = {
    "twigo://prod-eu/note/a": 0,
    "twigo://prod-eu/note/b": 400,
  };
  Object.defineProperty(HTMLElement.prototype, "offsetLeft", {
    configurable: true,
    get(this: HTMLElement) {
      return left[this.dataset.tabPanelId ?? ""] ?? 0;
    },
  });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this.dataset.tabPanelId === undefined ? 0 : 220;
    },
  });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this.classList.contains("dv-tabs-container") ? 300 : 0;
    },
  });
  try {
    const workbench = await testWorkbench(createFake());
    workbench.editors.register({
      kind: "note",
      title: nameOf,
      component: ({ uri }) => <p>body of {uri}</p>,
      actions: Room,
    });
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open("twigo://prod-eu/note/a", { preview: false });
      workbench.editors.open("twigo://prod-eu/note/b", { preview: false });
    });
    await act(() => Promise.resolve());
    const list = document.querySelector(".dv-tabs-container");
    if (!list) throw new Error("no tab list");
    list.scrollLeft = 0;
    resizes.report(700);
    expect(list.scrollLeft).toBe(400);
    expect(into).not.toHaveBeenCalled();
    expect(
      [...document.querySelectorAll("*")].filter(
        (element) =>
          element !== list &&
          (element.scrollLeft !== 0 || element.scrollTop !== 0),
      ),
    ).toEqual([]);
  } finally {
    resizes.restore();
    Reflect.deleteProperty(HTMLElement.prototype, "offsetLeft");
    Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
  }
});

test("a tab's tooltip is what its editor says now, asked each time it opens, and none where the editor says none", async () => {
  const workbench = await testWorkbench(createFake());
  vi.useFakeTimers();
  try {
    let scope = "payments";
    workbench.editors.register({
      kind: "note",
      title: nameOf,
      tooltip: (uri) =>
        nameOf(uri) === "a" ? `prod-eu › ${scope}` : undefined,
      component: ({ uri }) => <p>body of {uri}</p>,
    });
    render(<WorkbenchView workbench={workbench} />);
    act(() => {
      workbench.editors.open("twigo://prod-eu/note/a");
      workbench.editors.open("twigo://prod-eu/note/b");
    });
    const hover = async (uri: string) => {
      const tab = [...document.querySelectorAll(".dv-tab")]
        .find(
          (each) =>
            each.textContent === uri.slice("twigo://prod-eu/note/".length),
        )
        ?.querySelector("[data-slot=tooltip-trigger]");
      if (!tab) throw new Error(`no tab for ${uri}`);
      fireEvent.pointerMove(tab, { pointerType: "mouse" });
      await act(() => vi.advanceTimersByTimeAsync(400));
      return tab;
    };
    const shown = () =>
      screen.queryAllByRole("tooltip").map((each) => each.textContent);

    const dismiss = async () => {
      for (const tab of document.querySelectorAll(
        "[data-slot=tooltip-trigger]",
      )) {
        fireEvent.pointerLeave(tab);
      }
      fireEvent.keyDown(document.body, { key: "Escape" });
      await act(() => vi.advanceTimersByTimeAsync(400));
    };

    await hover("twigo://prod-eu/note/a");
    expect(shown()).toEqual(["prod-eu › payments"]);
    await dismiss();
    expect(shown()).toEqual([]);

    scope = "checkout";
    await hover("twigo://prod-eu/note/a");
    expect(shown()).toEqual(["prod-eu › checkout"]);
    await dismiss();

    await hover("twigo://prod-eu/note/b");
    expect(shown()).toEqual([]);
  } finally {
    vi.useRealTimers();
  }
});

const MOUSE = { pointerType: "mouse" };

async function tabWithTooltip() {
  const workbench = await testWorkbench(createFake());
  vi.useFakeTimers();
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    tooltip: () => "prod-eu › payments",
    component: ({ uri }) => <p>body of {uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  const tab = document.querySelector(".dv-tab [data-slot=tooltip-trigger]");
  if (!tab) throw new Error("no tab");
  return {
    tab,
    shown: () => screen.queryAllByRole("tooltip").length,
    wait: (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms)),
  };
}

test("a tab pressed does not open its tooltip, however long the press is held", async () => {
  const { tab, shown, wait } = await tabWithTooltip();
  fireEvent.pointerMove(tab, MOUSE);
  fireEvent.pointerDown(tab, MOUSE);
  await wait(400);
  expect(shown()).toBe(0);
  await wait(2000);
  expect(shown()).toBe(0);
});

test.each([
  ["the button going up", fireEvent.pointerUp],
  ["the press being cancelled", fireEvent.pointerCancel],
])("a press ended by %s lets the tooltip open at its delay", async (_, end) => {
  const { tab, shown, wait } = await tabWithTooltip();
  fireEvent.pointerMove(tab, MOUSE);
  fireEvent.pointerDown(tab, MOUSE);
  end(tab, MOUSE);
  await wait(400);
  expect(shown()).toBe(1);
});

test("a press held past the delay and left by the pointer lets the next hover open the tooltip", async () => {
  const { tab, shown, wait } = await tabWithTooltip();
  fireEvent.pointerMove(tab, MOUSE);
  fireEvent.pointerDown(tab, MOUSE);
  await wait(400);
  expect(shown()).toBe(0);
  fireEvent.pointerLeave(tab, MOUSE);
  fireEvent.pointerMove(tab, MOUSE);
  await wait(400);
  expect(shown()).toBe(1);
});

test("the delay is kept after a press held past it, so a hover straight after waits for it again", async () => {
  const { tab, shown, wait } = await tabWithTooltip();
  fireEvent.pointerMove(tab, MOUSE);
  fireEvent.pointerDown(tab, MOUSE);
  await wait(400);
  fireEvent.pointerUp(tab, MOUSE);
  fireEvent.pointerLeave(tab, MOUSE);
  fireEvent.pointerMove(tab, MOUSE);
  await wait(100);
  expect(shown()).toBe(0);
  await wait(300);
  expect(shown()).toBe(1);
});

test("the tooltip closes as the pointer leaves the tab, with no move after it", async () => {
  const { tab, shown, wait } = await tabWithTooltip();
  fireEvent.pointerMove(tab, MOUSE);
  await wait(400);
  expect(shown()).toBe(1);
  fireEvent.pointerLeave(tab, MOUSE);
  expect(shown()).toBe(0);
});

const HOME = "twigo://prod-eu/home";
const A = "twigo://prod-eu/note/a";
const B = "twigo://prod-eu/note/b";

function withNotes(workbench: Workbench): void {
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
  });
}

function withHome(workbench: Workbench): void {
  workbench.editors.register({
    kind: "home",
    title: () => "Home",
    tooltip: (uri) => `Home of ${uri.host}`,
    icon: ({ className }) => <House className={className} />,
    permanent: (id) =>
      workbench.spaces.get(id)?.contexts.length === 1
        ? `twigo://${id}/home`
        : undefined,
    component: ({ uri }) => <p>the home at {uri}</p>,
  });
}

test("a space opens with its permanent editor first and active, and what opens after it stays behind it", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  expect(tabsIn("editor")).toEqual([HOME]);
  expect(workbench.editors.active).toBe(HOME);
  expect(screen.getByText(`the home at ${HOME}`)).toBeTruthy();
  expect(screen.queryByText("Go to resource")).toBeNull();

  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
    workbench.editors.open("twigo://prod-eu/note/b", { side: false });
  });
  expect(tabsIn("editor")).toEqual([
    HOME,
    "twigo://prod-eu/note/a",
    "twigo://prod-eu/note/b",
  ]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/b");
});

test("a layout saved without the permanent editor gains it first and keeps its active editor, and one saved with it loads as it was", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  const first = render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
    workbench.editors.open("twigo://prod-eu/note/b");
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  first.unmount();

  withHome(workbench);
  for (let start = 0; start < 2; start++) {
    const shown = render(<WorkbenchView workbench={workbench} />);
    expect(tabsIn("editor")).toEqual([
      HOME,
      "twigo://prod-eu/note/a",
      "twigo://prod-eu/note/b",
    ]);
    expect(workbench.editors.active).toBe("twigo://prod-eu/note/a");
    shown.unmount();
  }
});

test("a space of several contexts has no permanent editor, its empty editor area shows the key hints, and an editor opened in it shares its group with none", async () => {
  const fake = createFake();
  fake.contexts(context("dev"), context("qa"));
  fake.reply("spaces_list", [space("duo", ["dev", "qa"])]);
  const workbench = await testWorkbench(fake);
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  expect(workbench.spaces.active?.id).toBe("duo");
  expect(tabsIn("editor")).toEqual([]);
  expect(screen.getByText("Go to resource")).toBeTruthy();
  act(() => {
    workbench.editors.open("twigo://duo/note/a");
  });
  expect(tabsIn("editor")).toEqual(["twigo://duo/note/a"]);
  expect(workbench.editors.sharesGroupWithPermanent("twigo://duo/note/a")).toBe(
    false,
  );
});

function dragStarted(element: HTMLElement): boolean {
  const event = createEvent.dragStart(element);
  fireEvent(element, event);
  return event.defaultPrevented;
}

test("the permanent editor's tab and its group are not dragged, and the tabs of the others are", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  expect(dragStarted(tabOf(HOME))).toBe(true);
  expect(dragStarted(stripOf("editor"))).toBe(true);
  expect(dragStarted(tabOf("twigo://prod-eu/note/a"))).toBe(false);
});

describe("a tab dropped on the permanent editor's tab", () => {
  const stubbed = (): (() => void) => {
    const sized = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockImplementation(function (this: HTMLElement) {
        return this.classList.contains("dv-tab")
          ? new DOMRect(0, 0, 100, 28)
          : new DOMRect();
      });
    for (const [property, size] of [
      ["offsetWidth", 100],
      ["offsetHeight", 28],
    ] as const) {
      Object.defineProperty(HTMLElement.prototype, property, {
        configurable: true,
        get(this: HTMLElement) {
          return this.classList.contains("dv-tab") ? size : 0;
        },
      });
    }
    return () => {
      sized.mockRestore();
      Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
      Reflect.deleteProperty(HTMLElement.prototype, "offsetHeight");
    };
  };

  test.each([
    ["before it is refused", 10, [HOME, A, B]],
    ["after it lands in front of the others", 90, [HOME, B, A]],
  ])("%s", async (_where, clientX, order) => {
    const restore = stubbed();
    try {
      const workbench = await testWorkbench(createFake());
      withNotes(workbench);
      withHome(workbench);
      render(<WorkbenchView workbench={workbench} />);
      act(() => {
        workbench.editors.open(A);
        workbench.editors.open(B);
      });
      const dragged = tabOf(B);
      fireEvent.dragStart(dragged);
      for (const make of [
        createEvent.dragEnter,
        createEvent.dragOver,
        createEvent.drop,
      ]) {
        const event = make(tabOf(HOME));
        Object.defineProperties(event, {
          clientX: { value: clientX },
          clientY: { value: 14 },
        });
        fireEvent(tabOf(HOME), event);
      }
      fireEvent.dragEnd(dragged);
      expect(tabsIn("editor")).toEqual(order);
    } finally {
      restore();
    }
  });
});

test("the permanent editor does not move into a group of its own, nor float, by a command or a shift press", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open(A);
  });
  const groups = () => document.querySelectorAll(".dv-groupview").length;
  const before = groups();
  const move = () =>
    act(async () => {
      await workbench.commands.execute(
        "workbench.action.moveEditorToRightGroup",
        workbench.keys.lookup(null),
      );
    });
  act(() => {
    workbench.editors.activate(HOME);
  });
  await move();
  expect(groups()).toBe(before);
  fireEvent.pointerDown(tabOf(HOME), { button: 0, shiftKey: true });
  expect(document.querySelector(".dv-resize-container")).toBeNull();
  act(() => {
    workbench.editors.activate(A);
  });
  await move();
  expect(groups()).toBe(before + 1);
  expect(tabsIn("editor")).toEqual([HOME, A]);
});

test("nothing that closes an editor closes the permanent one: close, dismiss, the command and its key, a middle click and Delete on its tab", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open(A);
    workbench.editors.open(B);
  });
  const middleClick = (inTab: HTMLElement) =>
    fireEvent(
      inTab,
      new MouseEvent("auxclick", {
        button: 1,
        bubbles: true,
        cancelable: true,
      }),
    );

  act(() => {
    workbench.editors.close(HOME);
    workbench.editors.dismiss(HOME);
    middleClick(within(tabOf(HOME)).getByRole("img", { name: "Home" }));
  });
  expect(tabsIn("editor")).toEqual([HOME, A, B]);
  act(() => {
    fireEvent.keyDown(tabOf(HOME), { key: "Delete" });
  });
  expect(tabsIn("editor")).toEqual([HOME, A, B]);
  act(() => {
    fireEvent.keyDown(tabOf(HOME), { key: "Backspace" });
  });
  expect(tabsIn("editor")).toEqual([HOME, A, B]);

  act(() => {
    workbench.editors.activate(HOME);
  });
  await act(async () => {
    await workbench.commands.execute(
      "workbench.action.closeActiveEditor",
      workbench.keys.lookup(null),
    );
  });
  expect(tabsIn("editor")).toEqual([HOME, A, B]);
  expect(workbench.editors.lastClosed("prod-eu")).toBeUndefined();

  act(() => {
    middleClick(within(tabOf(A)).getByText("a"));
    fireEvent.keyDown(tabOf(B), { key: "Delete" });
  });
  expect(tabsIn("editor")).toEqual([HOME]);
  expect(workbench.editors.active).toBe(HOME);
});

const FOR_THE_ACTIVE_EDITOR = [
  "workbench.action.closeActiveEditor",
  "workbench.action.keepEditor",
  "workbench.action.moveEditorToRightGroup",
  "workbench.action.moveEditorToBelowGroup",
];

test("the commands that close, keep or move the active editor are off while the permanent editor is active and no panel has the focus, and on for any other editor", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  const enabled = () =>
    FOR_THE_ACTIVE_EDITOR.map((id) =>
      workbench.commands.enabled(id, workbench.keys.lookup(null)),
    );
  expect(workbench.editors.active).toBe(HOME);
  expect(enabled()).toEqual([false, false, false, false]);

  act(() => {
    workbench.keys.set("panelFocus", true);
  });
  expect(enabled()).toEqual([true, true, true, true]);
  act(() => {
    workbench.keys.set("panelFocus", undefined);
  });

  act(() => {
    workbench.editors.open(A);
  });
  expect(enabled()).toEqual([true, true, true, true]);
  act(() => {
    workbench.editors.activate(HOME);
  });
  expect(enabled()).toEqual([false, false, false, false]);
});

test("an editor shares its group with the permanent editor while it is in the group that holds it, and not in a group of its own or when it is not open", async () => {
  const workbench = await testWorkbench(createFake());
  withNotes(workbench);
  withHome(workbench);
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open(A);
  });
  expect(workbench.editors.sharesGroupWithPermanent(A)).toBe(true);
  expect(workbench.editors.sharesGroupWithPermanent(HOME)).toBe(true);
  await act(async () => {
    await workbench.commands.execute(
      "workbench.action.moveEditorToRightGroup",
      workbench.keys.lookup(null),
    );
  });
  expect(workbench.editors.sharesGroupWithPermanent(A)).toBe(false);
  expect(workbench.editors.sharesGroupWithPermanent(HOME)).toBe(true);
  expect(workbench.editors.sharesGroupWithPermanent("twigo://x/note/z")).toBe(
    false,
  );
});

test("the permanent editor's row in the tab overflow list is named once, by its words, and its tab by its icon", async () => {
  const workbench = await testWorkbench(createFake());
  withHome(workbench);
  const row = (tabLocation: IDockviewPanelHeaderProps["tabLocation"]) =>
    render(
      <EditorTab
        {...({
          api: {
            id: HOME,
            title: "Home",
            group: { id: "1" },
            onDidGroupChange: () => ({ dispose: () => undefined }),
          },
          params: { uri: HOME, preview: false },
          tabLocation,
        } as unknown as IDockviewPanelHeaderProps)}
      />,
      { wrapper: inWorkbench(workbench) },
    );
  const overflow = row("headerOverflow");
  expect(overflow.container.textContent).toBe("Home");
  expect(within(overflow.container).queryAllByRole("img")).toHaveLength(0);
  overflow.unmount();
  const header = row("header");
  expect(header.container.textContent).toBe("");
  expect(
    within(header.container).getAllByRole("img", { name: "Home" }),
  ).toHaveLength(1);
});
