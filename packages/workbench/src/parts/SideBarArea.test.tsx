import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Box } from "lucide-react";
import { afterAll, afterEach, beforeAll, expect, test, vi } from "vitest";
import {
  ACCESS,
  context,
  createFake,
  space,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { Changes } from "../changes";
import { testWorkbench, threeSpaces } from "../fake";
import { QuickAccessWidget } from "../quickaccess/QuickAccessWidget";
import { useChanges } from "../react";
import type { Workbench } from "../services";
import type { SpaceConnection, SpaceCount } from "../spaces/status";
import { inWorkbench } from "../testing";
import type {
  Folds,
  Place,
  PlaceGroup,
  Places,
  PlaceSource,
} from "../views/registry";
import { SideBarArea } from "./SideBarArea";

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

afterAll(() => {
  Reflect.deleteProperty(Element.prototype, "scrollIntoView");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const bar = (workbench: Workbench) =>
  render(<SideBarArea />, { wrapper: inWorkbench(workbench) });

const clusters = () => screen.getByRole("navigation", { name: "Clusters" });

const cluster = (name: string) =>
  within(clusters()).getByRole("button", { name });

/** The names of the cluster rows, from the top. */
const rows = () =>
  [...clusters().querySelectorAll("button[aria-current]")].map(
    (row) => row.querySelector(".sr-only")?.textContent,
  );

function statusOf(
  workbench: Workbench,
  status: (space: string) => SpaceConnection | undefined,
) {
  const changes = new Changes();
  workbench.spaceStatus.register({ changes, status });
  return () => {
    act(() => {
      changes.emit();
    });
  };
}

test("a row per cluster, the active one current, and a click switches", async () => {
  const workbench = await testWorkbench(threeSpaces());
  bar(workbench);
  expect(rows()).toEqual(["prod-eu", "staging", "dev"]);
  expect(cluster("prod-eu").getAttribute("aria-current")).toBe("true");
  fireEvent.click(cluster("dev"));
  expect(workbench.spaces.active?.id).toBe("dev");
  expect(cluster("dev").getAttribute("aria-current")).toBe("true");
  expect(workbench.keys.lookup(null)("context.name")).toBe("dev");
});

test("a row shows its name without what every context of its kind shares, and is named by its whole name", async () => {
  const fake = createFake();
  fake.contexts(context("kind-sandbox"));
  fake.reply("spaces_list", [space("kind-sandbox")]);
  const workbench = await testWorkbench(fake);
  bar(workbench);
  const row = cluster("kind-sandbox");
  expect(row.querySelector("[aria-hidden]:not(svg)")).not.toBeNull();
  expect(row.textContent).toContain("sandbox");
  expect(row.querySelector(".sr-only")?.textContent).toBe("kind-sandbox");
});

test("a row's dot and tooltip follow its connection, and only a cluster that is not reached has a dot", async () => {
  const workbench = await testWorkbench(threeSpaces());
  let staging: SpaceConnection = { tone: "warn", label: "Reconnecting" };
  const changed = statusOf(workbench, (space) =>
    space === "staging" ? staging : { tone: "ok", label: "Connected" },
  );
  bar(workbench);
  const dot = (name: string, label: string) =>
    within(cluster(name)).queryByRole("img", { name: label });
  expect(within(cluster("prod-eu")).queryByRole("img")).toBeNull();
  expect(dot("staging Reconnecting", "Reconnecting")?.classList).toContain(
    "animate-pulse",
  );
  fireEvent.focus(cluster("staging Reconnecting"));
  expect(screen.getByRole("tooltip").textContent).toBe("staging⌘2Reconnecting");

  staging = {
    tone: "error",
    label: "Unauthorized",
    failing: { uncounted: "Pods not counted until you open the cluster" },
  };
  changed();
  expect(dot("staging Unauthorized", "Unauthorized")?.classList).toContain(
    "bg-error",
  );
  expect(screen.getByRole("tooltip").textContent).toBe(
    "staging⌘2UnauthorizedPods not counted until you open the cluster",
  );
});

test("the tooltip of a row says the version of its cluster once known", async () => {
  const workbench = await testWorkbench(threeSpaces());
  statusOf(workbench, () => ({
    tone: "ok",
    label: "Connected",
    version: "v1.37.0",
  }));
  bar(workbench);
  fireEvent.focus(cluster("staging"));
  expect(screen.getByRole("tooltip").textContent).toBe(
    "staging⌘2ConnectedKubernetes v1.37.0",
  );
});

test("the active cluster's card says it is not reached in the mode's place, over a bar of its pods that stays and is dimmed", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const health = { failing: 1, pending: 0, healthy: 9, words: "1 of 10 fail" };
  let status: SpaceConnection = { tone: "ok", label: "Connected", health };
  const changed = statusOf(workbench, () => status);
  bar(workbench);
  const mode = () => screen.getByRole("button", { name: /^Mode of prod-eu/ });
  const pods = () => screen.getByRole("img", { name: "1 of 10 fail" });
  expect(mode().textContent).toContain("Production · read-only");
  expect(pods().classList).not.toContain("opacity-40");
  status = {
    tone: "warn",
    label: "Reconnecting: connection refused",
    trouble: "reconnecting",
    health,
  };
  changed();
  expect(mode().textContent).toContain("Production · reconnecting");
  expect(pods().classList).toContain("opacity-40");
});

/** What the active cluster's card says. */
const card = () => {
  const found = clusters()
    .querySelector<HTMLElement>('button[aria-current="true"]')
    ?.closest<HTMLElement>(".isolate");
  if (!found) throw new Error("no active cluster");
  return found;
};

test("the active cluster's card says its namespaces and opens their picker", async () => {
  const workbench = await testWorkbench(threeSpaces());
  bar(workbench);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth", "payments"],
    }));
  });
  const picker = screen.getByRole("button", {
    name: "Select namespace, auth +1",
  });
  expect(card().contains(picker)).toBe(true);
  fireEvent.click(picker);
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});

const QUARTER_HOUR = 15 * 60_000;

const unlockedNow = () =>
  context("prod-eu", {
    color: "red",
    access: unlocked(Date.now() + QUARTER_HOUR),
  });

const production = () =>
  context("prod-eu", { color: "red", access: ACCESS.production });

test("the active cluster's card counts an unlock down while it lasts, anew with a new one, and is without it on another cluster", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const fake = threeSpaces();
  const workbench = await testWorkbench(fake);
  bar(workbench);
  const left = () => screen.queryByText(/^Locks again in/)?.textContent;
  expect(left()).toBeUndefined();
  act(() => {
    fake.contexts(unlockedNow());
  });
  expect(left()).toBe("Locks again in 15:00");
  expect(card().textContent).toContain("Locks again in 15:00");
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(left()).toBe("Locks again in 14:00");

  act(() => {
    workbench.spaces.select("dev");
  });
  expect(left()).toBeUndefined();
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(left()).toBe("Locks again in 14:00");

  act(() => {
    fake.contexts(unlockedNow());
  });
  expect(left()).toBe("Locks again in 15:00");
  act(() => {
    fake.contexts(production());
  });
  expect(left()).toBeUndefined();
});

test("Lock now on the card asks Rust to relock the context, and the count goes when the catalog says it is locked", async () => {
  const fake = threeSpaces();
  fake.reply("context_relock", () => {
    fake.contexts(production());
    return null;
  });
  const workbench = await testWorkbench(fake);
  bar(workbench);
  act(() => {
    fake.contexts(unlockedNow());
  });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Lock now" }));
    await Promise.resolve();
  });
  expect(fake.requests("context_relock")).toEqual(["prod-eu"]);
  expect(screen.queryByText(/^Locks again in/)).toBeNull();
});

test("a row counts what fails in its cluster and is named with it, and its tooltip says the count, the namespaces it leaves out, or why there is none", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const failing = new Map<string, SpaceCount>([
    [
      "prod-eu",
      {
        count: 2,
        words: "2 pods failing",
        uncounted: "Pods of ledger not counted: you may not list them",
      },
    ],
    ["dev", { uncounted: "Pods not counted: you may not list them" }],
  ]);
  const changed = statusOf(workbench, (space) => {
    const count = failing.get(space);
    return { tone: "idle", label: "Idle", ...(count && { failing: count }) };
  });
  bar(workbench);
  const prod = cluster("prod-eu 2 pods failing");
  expect(
    within(prod).getByRole("img", { name: "2 pods failing" }).textContent,
  ).toBe("2");
  fireEvent.focus(prod);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "prod-euProduction · read-only⌘1Idle2 pods failingPods of ledger not counted: you may not list them",
  );
  fireEvent.blur(prod);

  const dev = cluster("dev");
  fireEvent.focus(dev);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "dev⌘3IdlePods not counted: you may not list them",
  );
  fireEvent.blur(dev);

  failing.set("prod-eu", { count: 1_204, words: "1,204 pods failing" });
  changed();
  expect(cluster("prod-eu 1,204 pods failing")).not.toBeNull();
});

test("a row's tooltip is bounded by the room Radix leaves beside the bar, keeps its facts on one line and cuts the names of its contexts in the middle", async () => {
  const names = ["prod-eu", "prod-us"].map(
    (name) => `arn:aws:eks:eu-west-1:123456789012:cluster/${name}`,
  );
  const fake = threeSpaces();
  fake.contexts(...names.map((name) => context(name)));
  fake.reply("spaces_list", [space("both", names)]);
  const workbench = await testWorkbench(fake);
  statusOf(workbench, () => ({
    tone: "idle",
    label: "Idle",
    failing: { count: 2, words: "2 pods failing" },
  }));
  bar(workbench);
  fireEvent.focus(cluster("both 2 pods failing"));
  const content = screen
    .getByRole("tooltip")
    .closest<HTMLElement>("[data-slot=tooltip-content]");
  expect(content?.classList).toContain(
    "max-w-(--radix-tooltip-content-available-width)",
  );
  const line = content?.querySelector(".whitespace-nowrap");
  const [contexts, ...facts] = [...(line?.children ?? [])];
  expect(facts.map((fact) => fact.textContent)).toEqual([
    "⌘1",
    "Idle",
    "2 pods failing",
  ]);
  expect(contexts?.textContent).toBe(names.join(" + "));
});

test("a row carries a shut lock while its mode holds writes back, an open one while an unlock lifts that, and none otherwise, and the active one says its mode in a chip instead", async () => {
  const fake = threeSpaces();
  const workbench = await testWorkbench(fake);
  bar(workbench);
  const lock = (name: string) =>
    cluster(name).querySelector<HTMLElement>("[data-lock]")?.dataset.lock;
  expect(lock("prod-eu")).toBeUndefined();
  expect(
    within(card()).getByRole("button", {
      name: "Mode of prod-eu: Production · read-only",
    }).textContent,
  ).toContain("Production · read-only");

  act(() => {
    workbench.spaces.select("staging");
  });
  expect(lock("prod-eu")).toBe("shut");
  expect(lock("staging")).toBeUndefined();
  expect(lock("dev")).toBeUndefined();

  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: unlocked(Date.now() + QUARTER_HOUR),
      }),
    );
  });
  expect(lock("prod-eu")).toBe("open");
  fireEvent.focus(cluster("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Production · unlocked",
  );
});

test("a row of a context nobody marked says so in its tooltip", async () => {
  const workbench = await testWorkbench(threeSpaces());
  await act(() => workbench.spaces.open("qa"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  bar(workbench);
  fireEvent.focus(cluster("qa"));
  expect(screen.getByRole("tooltip").textContent).toContain("Not marked");
});

test("a row's menu picks the colour of its own cluster, in a picker that has the focus", async () => {
  const workbench = await testWorkbench(threeSpaces());
  await act(() => workbench.spaces.open("qa"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  render(
    <>
      <SideBarArea />
      <QuickAccessWidget />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  fireEvent.contextMenu(cluster("qa"));
  fireEvent.click(screen.getByRole("menuitem", { name: /Set Cluster Colour/ }));
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  const picker = document.activeElement ?? document.body;
  expect(picker.getAttribute("placeholder")).toBe("Colour of qa");

  fireEvent.change(picker, { target: { value: "purple" } });
  fireEvent.keyDown(picker, { key: "Enter", code: "Enter" });
  await act(() => Promise.resolve());
  expect(workbench.colors.of("qa")).toBe("purple");
  expect(workbench.colors.of("prod-eu")).toBe("red");
});

test("Open a cluster opens quick access on the contexts, and so does the row that stands where none is open", async () => {
  const fake = createFake();
  fake.reply("spaces_list", []);
  fake.reply("contexts_watch", () => ({ contexts: [], failures: [] }));
  const workbench = await testWorkbench(fake);
  bar(workbench);
  fireEvent.click(screen.getByRole("button", { name: "Open a cluster" }));
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
  act(() => {
    workbench.quickAccess.hide();
  });
  fireEvent.click(screen.getByRole("button", { name: /^No cluster open/ }));
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
  expect(screen.queryByRole("tree")).toBeNull();
});

test("under the active cluster's name its pods' health is a picture named by its words, and a neutral one while they are not counted", async () => {
  const workbench = await testWorkbench(threeSpaces());
  let now: SpaceConnection = { tone: "ok", label: "Connected" };
  const changed = statusOf(workbench, () => now);
  bar(workbench);
  const picture = () => within(clusters()).getByRole("img").ariaLabel;
  expect(picture()).toBe("Pods not counted");
  const words = "412 pods, 3 failing";
  now = { ...now, health: { failing: 3, pending: 0, healthy: 409, words } };
  changed();
  expect(picture()).toBe(words);
  now = { tone: "ok", label: "Connected" };
  changed();
  expect(picture()).toBe("Pods not counted");
});

async function manyClusters(count: number, fake: FakeBackend = createFake()) {
  fake.contexts(
    ...Array.from({ length: count - 1 }, (_, at) =>
      context(`c${String(at + 2)}`),
    ),
  );
  const workbench = await testWorkbench(fake);
  statusOf(workbench, (space) => ({
    tone: "idle",
    label: "Idle",
    ...((space === "c7" || space === "c8") && {
      failing: { count: 2, words: "2 pods failing" },
    }),
  }));
  return workbench;
}

test("past six, the rest wait behind a row that says how many fail among them, and Show fewer takes them back", async () => {
  const workbench = await manyClusters(8);
  bar(workbench);
  expect(rows()).toEqual(["prod-eu", "c2", "c3", "c4", "c5", "c6"]);
  fireEvent.click(screen.getByRole("button", { name: "2 more 4 failing" }));
  expect(rows()).toHaveLength(8);
  fireEvent.click(screen.getByRole("button", { name: "Show fewer" }));
  expect(rows()).toHaveLength(6);
});

test("the active cluster shows even past the sixth, and a seventh alone takes no row to show it", async () => {
  const workbench = await manyClusters(8);
  act(() => {
    workbench.spaces.select("c8");
  });
  const view = bar(workbench);
  expect(rows()).toEqual(["prod-eu", "c2", "c3", "c4", "c5", "c6", "c8"]);
  expect(screen.getByRole("button", { name: /^1 more/ })).not.toBeNull();
  view.unmount();

  const seven = await manyClusters(7);
  bar(seven);
  expect(rows()).toHaveLength(7);
  expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
});

test("the caption folds the clusters to the active one, says how many fail among the rest, and is kept", async () => {
  const workbench = await manyClusters(8);
  const view = bar(workbench);
  fireEvent.click(screen.getByRole("button", { name: "Clusters" }));
  expect(rows()).toEqual(["prod-eu"]);
  expect(
    within(clusters()).getByRole("img", { name: "4 failing" }),
  ).not.toBeNull();
  expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
  view.unmount();
  bar(workbench);
  expect(rows()).toEqual(["prod-eu"]);
  fireEvent.click(screen.getByRole("button", { name: "Clusters" }));
  expect(rows()).toHaveLength(6);
});

test("Hide the side bar hides it", async () => {
  const workbench = await testWorkbench(threeSpaces());
  bar(workbench);
  fireEvent.click(screen.getByRole("button", { name: "Hide the side bar" }));
  expect(workbench.sideBar.shown).toBe(false);
});

const place = (
  uri: string,
  total?: number,
  rest: Partial<Place> = {},
): Place => ({
  uri,
  label: uri,
  icon: Box,
  ...(total !== undefined && { numbers: { total } }),
  ...rest,
});

/** A source of one set of places, which the test changes as numbers would. */
function source(
  workbench: Workbench,
  id: string,
  order: number,
  places: (space: string, folds: Folds) => Places,
) {
  const changes = new Changes();
  const registered: PlaceSource = {
    id,
    order,
    usePlaces: (space, folds) => {
      useChanges(changes);
      return places(space, folds);
    },
  };
  act(() => {
    workbench.views.registerPlaces(registered);
  });
  return () => {
    act(() => {
      changes.emit();
    });
  };
}

const items = () =>
  screen
    .queryAllByRole("treeitem")
    .map((row) => row.textContent.replace(/\s+/g, " ").trim());

test("the places of every source are one list in their order, and a place opens its editor, kept on a double click", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const open = vi.spyOn(workbench.editors, "open").mockImplementation(() => {
    return undefined;
  });
  source(workbench, "b", 200, () => ({
    groups: [{ id: "two", places: [place("twigo://prod-eu/two", 2)] }],
  }));
  source(workbench, "a", 100, () => ({
    groups: [{ id: "one", places: [place("twigo://prod-eu/one")] }],
  }));
  bar(workbench);
  expect(items()).toEqual(["twigo://prod-eu/one", "twigo://prod-eu/two 2"]);
  fireEvent.click(screen.getByRole("treeitem", { name: /one/ }));
  expect(open).toHaveBeenLastCalledWith("twigo://prod-eu/one", {
    preview: true,
    preserveFocus: true,
  });
  fireEvent.doubleClick(screen.getByRole("treeitem", { name: /one/ }));
  expect(open).toHaveBeenLastCalledWith("twigo://prod-eu/one", {
    preview: false,
    preserveFocus: true,
  });
});

test("what a person folds is kept for its cluster", async () => {
  const workbench = await testWorkbench(threeSpaces());
  source(workbench, "kinds", 500, (_, folds) => ({
    groups: [
      {
        id: "Workloads",
        caption: "Workloads",
        open: folds.isOpen("Workloads", true),
        places: [place("twigo://prod-eu/pods")],
      },
    ],
  }));
  bar(workbench);
  fireEvent.click(screen.getByRole("treeitem", { name: "Workloads" }));
  expect(items()).toEqual(["Workloads"]);
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(items()).toHaveLength(2);
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(items()).toEqual(["Workloads"]);
});

/** A group that folds its empty places, whose totals the test changes. */
function counted(
  workbench: Workbench,
  start: Readonly<Record<string, number | undefined>> = {
    pods: 3,
    jobs: 0,
    cronjobs: 0,
  },
) {
  const totals = new Map(Object.entries(start));
  const changed = source(workbench, "kinds", 500, () => {
    const group: PlaceGroup = {
      id: "Workloads",
      caption: "Workloads",
      foldsEmpty: true,
      places: [...totals].map(([uri, total]) => place(uri, total)),
    };
    return { groups: [group] };
  });
  return (uri: string, total: number) => {
    totals.set(uri, total);
    changed();
  };
}

test("a place that had something stays at nothing until the scope changes or its cluster is shown again", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const set = counted(workbench);
  bar(workbench);
  expect(screen.getByRole("button", { name: "2 empty" })).not.toBeNull();
  set("pods", 0);
  expect(screen.getByRole("treeitem", { name: "pods 0" })).not.toBeNull();
  expect(screen.getByRole("button", { name: "2 empty" })).not.toBeNull();

  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["shop"],
    }));
  });
  expect(screen.queryByRole("treeitem", { name: "pods 0" })).toBeNull();
  expect(screen.getByRole("button", { name: "3 empty" })).not.toBeNull();

  set("jobs", 1);
  set("jobs", 0);
  expect(screen.getByRole("treeitem", { name: "jobs 0" })).not.toBeNull();
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(screen.queryByRole("treeitem", { name: "jobs 0" })).toBeNull();
});

test("a place that had something does not stay at nothing once its source has loaded anew", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const kinds = (total: number): Places => ({
    groups: [
      {
        id: "Workloads",
        caption: "Workloads",
        foldsEmpty: true,
        places: [place("pods", total)],
      },
    ],
  });
  let now = kinds(3);
  const changed = source(workbench, "kinds", 500, () => now);
  const say = (next: Places) => {
    now = next;
    changed();
  };
  bar(workbench);
  expect(screen.getByRole("treeitem", { name: "pods 3" })).not.toBeNull();
  say({ groups: [], loading: true });
  say(kinds(0));
  expect(screen.queryByRole("treeitem", { name: "pods 0" })).toBeNull();
  expect(screen.getByRole("button", { name: "1 empty" })).not.toBeNull();
});

test("a place that showed before its number came stays at nothing while the pointer is over the list, though the list came under it", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const set = counted(workbench, { pods: 3, jobs: undefined });
  bar(workbench);
  const pods = screen.getByRole("treeitem", { name: "pods 3" });
  fireEvent.pointerOver(pods, { relatedTarget: cluster("staging") });
  set("jobs", 0);
  expect(screen.getByRole("treeitem", { name: "jobs 0" })).not.toBeNull();
  fireEvent.pointerLeave(pods);
  expect(screen.queryByRole("treeitem", { name: "jobs 0" })).toBeNull();
  expect(screen.getByRole("button", { name: "1 empty" })).not.toBeNull();
});

test("N empty shows the empty places, and Hide empty takes back every one, the ones that had something too", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const set = counted(workbench);
  bar(workbench);
  set("pods", 0);
  fireEvent.click(screen.getByRole("button", { name: "2 empty" }));
  expect(screen.getAllByRole("treeitem")).toHaveLength(4);
  fireEvent.click(screen.getByRole("button", { name: "Hide empty" }));
  expect(screen.getAllByRole("treeitem")).toHaveLength(1);
  expect(screen.getByRole("button", { name: "3 empty" })).not.toBeNull();
});

test("a skeleton stands for places on their way, and a source's notice goes under the rows", async () => {
  const workbench = await testWorkbench(threeSpaces());
  source(workbench, "kinds", 500, () => ({
    groups: [],
    loading: true,
    notice: <p>no more kinds</p>,
  }));
  const { container } = bar(workbench);
  expect(container.querySelector("[aria-busy]")).not.toBeNull();
  const notice = screen.getByText("no more kinds");
  expect(screen.getByRole("tree").contains(notice)).toBe(false);
});

test("a source that throws leaves the clusters", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const workbench = await testWorkbench(threeSpaces());
  source(workbench, "broken", 100, () => {
    throw new Error("kinds broke");
  });
  bar(workbench);
  expect(screen.getByText("Places crashed")).not.toBeNull();
  expect(rows()).toEqual(["prod-eu", "staging", "dev"]);
});
