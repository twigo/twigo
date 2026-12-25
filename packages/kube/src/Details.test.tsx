import { Profiler } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { Column, ObjectEvent, Overview, RequestOf } from "@twigo/protocol";
import {
  createFake,
  firstBatch,
  listBatch,
  objectBatch,
  row,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { KUBE_KEYS } from "./contextKeys";
import { inWorkbench } from "@twigo/workbench/testing";
import { Details } from "./Details";
import type { Selected } from "./selection";
import { createServices } from "./services";
import {
  answering,
  METERED_POD_COLUMNS,
  opened,
  pods,
  restarted,
  serving,
  viewing,
} from "../test/cluster";
import { openList } from "../test/fake";
import {
  expectButtons,
  hoverIcons,
  narrowHeaderCopies,
  settle,
} from "../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { ROLLOUT_STUCK } from "../test/object";

vi.mock("./edit/YamlEditor", () => ({ default: () => <div /> }));

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const rows = () => screen.getAllByRole("row").slice(1);
const nameOf = (row: HTMLElement | undefined) =>
  row?.querySelector('[data-column="Name"]')?.textContent ?? "";
const headers = () =>
  screen.getAllByRole("columnheader").map((header) => header.textContent);
const details = () =>
  screen.queryByRole("complementary", { name: "Pod details" });
const shown = () => {
  const aside = details();
  if (!aside) throw new Error("no details");
  return aside;
};
const grid = () => screen.getByRole("grid");
const key = (code: string, init: KeyboardEventInit = {}) => {
  fireEvent.keyDown(grid(), { code, key: code, ...init });
};
const focusGrid = () => {
  act(() => {
    grid().focus();
  });
};
const tab = (name: string) =>
  within(
    within(shown()).getByRole("tablist", { name: "Views of the object" }),
  ).getByRole("tab", { name: new RegExp(`^${name}`) });
const EVERY_COLUMN = [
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
];

type Edit = (
  batch: Pushed<"object_open">,
  open: RequestOf<"object_open">,
) => Pushed<"object_open">;

const unchanged: Edit = (batch) => batch;

function objects(fake: FakeBackend, edit: Edit = unchanged): FakeBackend {
  fake.reply("object_open", (open, stream) => {
    queueMicrotask(() => {
      stream.push(edit(opened(open), open));
    });
    return fake.streams("object_open").length;
  });
  return fake;
}

function unanswered(fake: FakeBackend): FakeBackend {
  fake.reply("object_open", () => fake.streams("object_open").length);
  return fake;
}

function arrives(fake: FakeBackend, edit: Edit = unchanged) {
  const object = fake.stream("object_open");
  act(() => {
    object.push(edit(opened(object.request), object.request));
  });
}

const cluster = () => viewing(createFake());

const crashing: Edit = (_, open) => opened(open, "pod-crashing");

const crashLooping = () =>
  objects(
    answering(
      serving(createFake()),
      firstBatch(
        METERED_POD_COLUMNS,
        pods(3, { statuses: ["CrashLoopBackOff"] }),
      ),
    ),
    crashing,
  );

describe("in a wide editor", () => {
  const layout = withScreenSize(1000);

  test("the details stand beside the list, whose columns leave as the details narrow it and come back as it widens", async () => {
    await openList(cluster());
    expect(headers()).toEqual(EVERY_COLUMN);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    expect(shown().className).not.toContain("absolute");
    expect(shown().style.minWidth).toBe("320px");
    layout.resize(grid(), 530);
    expect(headers()).toEqual(["", "Name", "Ready", "Status", "", ""]);
    fireEvent.click(
      within(shown()).getByRole("button", { name: "Close details" }),
    );
    await settle(1);
    expect(details()).toBeNull();
    layout.resize(grid(), 1000);
    expect(headers()).toEqual(EVERY_COLUMN);
  });

  const ROOM = 600;
  const widthOf = () => shown().style.width;
  const strip = () =>
    within(shown()).getByRole("separator", { name: "Resize details" });
  const onScreen = () => {
    shown().getBoundingClientRect = () =>
      new DOMRect(0, 0, Math.min(Number.parseInt(widthOf(), 10), ROOM), 600);
  };
  const drag = (to: number) => {
    onScreen();
    fireEvent.pointerDown(strip(), { clientX: 700, pointerId: 1 });
    fireEvent.pointerMove(strip(), { clientX: to, pointerId: 1 });
    fireEvent.pointerUp(strip(), { pointerId: 1 });
  };

  test("the width the user dragged the details to is the app's: a close keeps it, and so does a restart", async () => {
    const fake = cluster();
    const workbench = await openList(fake);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    expect(widthOf()).toBe("470px");
    drag(600);
    expect(widthOf()).toBe("570px");
    fireEvent.click(
      within(shown()).getByRole("button", { name: "Close details" }),
    );
    await settle(1);
    fireEvent.click(rows()[1] ?? document.body);
    await settle(1);
    expect(widthOf()).toBe("570px");
    drag(900);
    expect(widthOf()).toBe("370px");
    drag(1400);
    expect(widthOf()).toBe("320px");

    drag(500);
    const written = workbench.state.settled();
    await act(() => vi.advanceTimersByTimeAsync(100));
    await written;
    cleanup();
    await openList(restarted(fake, cluster()));
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    expect(widthOf()).toBe("520px");
  });

  test("a drag starts from the width on screen and keeps the width it ended at, which the editor's room may have cut", async () => {
    const workbench = await openList(cluster());
    workbench.sizes.set("inspector", 900);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    expect(widthOf()).toBe("900px");
    onScreen();
    fireEvent.pointerDown(strip(), { clientX: 700, pointerId: 1 });
    fireEvent.pointerMove(strip(), { clientX: 650, pointerId: 1 });
    expect(widthOf()).toBe("650px");
    onScreen();
    fireEvent.pointerUp(strip(), { pointerId: 1 });
    expect(workbench.sizes.get("inspector")).toBe(ROOM);
    expect(widthOf()).toBe("600px");
  });

  test("a click on the resize strip changes no width", async () => {
    const workbench = await openList(cluster());
    workbench.sizes.set("inspector", 900);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    onScreen();
    fireEvent.pointerDown(strip(), { clientX: 700, pointerId: 1 });
    fireEvent.pointerUp(strip(), { pointerId: 1 });
    expect(workbench.sizes.get("inspector")).toBe(900);
  });

  test("the header shows the row's status as a pill, and its top owner and its node open", async () => {
    const workbench = await openList(crashLooping());
    fireEvent.click(rows()[0] ?? document.body);
    await settle();
    narrowHeaderCopies(layout, shown());
    const header = within(shown().querySelector("header") ?? document.body);
    const verdict = within(header.getByRole("group", { name: "Verdict" }));
    expect(verdict.getByText("CrashLoopBackOff").className).toContain(
      "text-error",
    );
    expect(verdict.getByText(/^Container \w+ keeps crashing$/)).toBeTruthy();
    const owner = header.getByRole("button", { name: /^Deployment / });
    const name = owner.ariaLabel?.replace(/^Deployment /, "");
    fireEvent.click(owner);
    await settle();
    expect(workbench.editors.active).toMatch(
      new RegExp(`^twigo://prod-eu/object/apps/v1/deployments/[^/]+/${name}$`),
    );

    const node = header.getByRole("button", { name: /^Node / });
    fireEvent.click(node);
    await settle();
    expect(workbench.editors.active).toMatch(
      /^twigo:\/\/prod-eu\/object\/\/v1\/nodes\/[^/]+$/,
    );
  });

  test("a kind whose list has no health column, and whose object says nothing, has no third line", async () => {
    await openList(cluster(), "twigo://prod-eu/list/v1/configmaps");
    fireEvent.click(rows()[0] ?? document.body);
    await settle();
    const configMap = screen.getByRole("complementary", {
      name: "ConfigMap details",
    });
    const header = within(configMap.querySelector("header") ?? document.body);
    expect(header.queryByRole("group", { name: "Verdict" })).toBeNull();
  });

  test("arrowing along pods, the strip keeps its four cells while the next object comes", async () => {
    const fake = unanswered(cluster());
    await openList(fake);
    focusGrid();
    key("KeyJ");
    key("Space", { key: " " });
    await settle(8);
    arrives(fake);
    await settle(2);
    const strip = () => within(shown()).getByLabelText("Vitals");
    const terms = () =>
      within(strip())
        .getAllByRole("term")
        .map((term) => term.textContent);
    expect(terms()).toEqual(["Ready", "Restarts", "CPU", "Memory"]);
    key("KeyJ");
    expect(terms()).toEqual(["Ready", "Restarts", "CPU", "Memory"]);
    const cpu = () =>
      within(strip()).getByText("CPU", { selector: "dt" }).nextElementSibling;
    expect(cpu()?.textContent).toBe("–");
    await settle(8);
    arrives(fake);
    await settle(8);
    expect(terms()).toEqual(["Ready", "Restarts", "CPU", "Memory"]);
  });

  test("e opens the details on YAML, and the view stays as the selection moves", async () => {
    await openList(cluster());
    focusGrid();
    key("KeyJ");
    await settle(2);
    expect(details()).toBeNull();
    key("KeyE");
    await settle();
    expect(shown().textContent).toContain(nameOf(rows()[0]));
    expect(tab("YAML").getAttribute("aria-selected")).toBe("true");
    expect(
      within(shown()).getByRole("tabpanel", { name: "YAML" }),
    ).toBeTruthy();

    key("KeyJ");
    await settle();
    expect(shown().textContent).toContain(nameOf(rows()[1]));
    expect(tab("YAML").getAttribute("aria-selected")).toBe("true");
    expect(tab("Overview").getAttribute("aria-selected")).toBe("false");
  });

  test("Space shows the details of the cursor's row and hides them again", async () => {
    await openList(cluster());
    focusGrid();
    key("KeyJ");
    await settle(2);
    expect(details()).toBeNull();
    key("Space", { key: " " });
    await settle(1);
    expect(shown().textContent).toContain(nameOf(rows()[0]));
    key("Space", { key: " " });
    await settle(1);
    expect(details()).toBeNull();
    expect(
      rows()[0]?.querySelector("[role=checkbox]")?.getAttribute("aria-checked"),
    ).toBe("false");
  });

  test("the details follow their row as it changes, and stay closed once closed", async () => {
    const script = scriptedPods(true);
    await openList(script.fake);
    const send = async (batch: Pushed<"list_subscribe">) => {
      act(() => {
        script.send(batch);
      });
      await settle(1);
    };
    await send(podsBatch({ "web-1": "Running", "web-2": "Running" }, true));
    fireEvent.contextMenu(rows()[0] ?? document.body);
    fireEvent.click(screen.getByRole("menuitem", { name: "Open Details" }));
    await settle(1);
    const header = () => shown().querySelector("header") ?? document.body;
    expect(within(header()).getByText("Running")).toBeTruthy();

    await send(podsBatch({ "web-1": "CrashLoopBackOff" }, false, 2));
    expect(within(header()).getByText("CrashLoopBackOff")).toBeTruthy();
    expect(within(shown()).getAllByText("CrashLoopBackOff")).toHaveLength(2);
    expect(within(header()).queryByText("Running")).toBeNull();

    fireEvent.click(
      within(shown()).getByRole("button", { name: "Close details" }),
    );
    await send(podsBatch({ "web-1": "Error" }, false, 2));
    expect(details()).toBeNull();
  });

  test("the header's row is a pod's pinned verbs, then More", async () => {
    await openList(cluster());
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    const row = within(shown()).getByRole("toolbar", { name: "Pod actions" });
    expectButtons(row, ["Logs", "Shell", "Forward", "More"]);
  });

  test("a pod whose Overview lists no running container draws Shell and Attach disabled, saying so, where a running pod's are enabled", async () => {
    await openList(cluster());
    const cell = (row: HTMLElement, column: string) =>
      row.querySelector(`[data-column="${column}"]`)?.textContent;
    const pod = (status: string, ready: string) => {
      const found = rows().find(
        (row) => cell(row, "Status") === status && cell(row, "Ready") === ready,
      );
      if (!found) throw new Error(`no ${status} pod of ${ready}`);
      return found;
    };
    const shell = () =>
      within(
        within(shown()).getByRole("toolbar", { name: "Pod actions" }),
      ).getByRole("button", { name: "Shell" });

    fireEvent.click(pod("Running", "1/1"));
    await settle(6);
    expect(shell().getAttribute("aria-disabled")).toBeNull();
    cleanup();

    const looping = unanswered(crashLooping());
    await openList(looping);
    fireEvent.click(pod("CrashLoopBackOff", "0/1"));
    await settle(6);
    expect(shell().getAttribute("aria-disabled")).toBeNull();
    arrives(looping, crashing);
    await settle(2);
    expect(shell().getAttribute("aria-disabled")).toBe("true");
    act(() => {
      shell().focus();
    });
    expect(screen.getByRole("tooltip").textContent).toContain(
      "No container runs",
    );
    fireEvent.pointerDown(
      within(shown()).getByRole("button", { name: "More" }),
      { button: 0, ctrlKey: false },
    );
    const attach = within(screen.getByRole("menu")).getByRole("menuitem", {
      name: /^Attach/,
    });
    expect(attach.getAttribute("aria-disabled")).toBe("true");
    expect(attach.textContent).toContain("No container runs");
  });

  test("a crash-looping pod's Shell is as disabled on the YAML view as on the Overview, and runs on both once a batch lists a running container", async () => {
    const fake = crashLooping();
    await openList(fake);
    const row = rows().find(
      (row) =>
        row.querySelector('[data-column="Status"]')?.textContent ===
          "CrashLoopBackOff" &&
        row.querySelector('[data-column="Ready"]')?.textContent === "0/1",
    );
    fireEvent.click(row ?? document.body);
    await settle(8);
    const shell = () =>
      within(
        within(shown()).getByRole("toolbar", { name: "Pod actions" }),
      ).getByRole("button", { name: "Shell" });
    expect(shell().getAttribute("aria-disabled")).toBe("true");

    fireEvent.click(tab("YAML"));
    await settle(8);
    expect(shell().getAttribute("aria-disabled")).toBe("true");

    const described = opened(
      fake.stream("object_open").request,
      "pod-crashing",
    ).overview;
    if (!described) throw new Error("no overview");
    const running: Overview = {
      ...described,
      sections: described.sections.map((section) => ({
        ...section,
        blocks: section.blocks.map((block) =>
          block.type === "containers"
            ? {
                ...block,
                containers: block.containers.map((container) => ({
                  ...container,
                  state: container.state && {
                    ...container.state,
                    running: true,
                  },
                })),
              }
            : block,
        ),
      })),
    };
    act(() => {
      fake.stream("object_open").push(objectBatch({ overview: running }));
    });
    await settle(2);
    expect(shell().getAttribute("aria-disabled")).toBeNull();
    fireEvent.click(tab("Overview"));
    await settle(2);
    expect(shell().getAttribute("aria-disabled")).toBeNull();
  });

  test("a kind with neither a health column nor vitals holds its third line while the next object comes, if the last one had a sentence", async () => {
    let said = "";
    const fake = unanswered(cluster());
    const stale: Edit = (batch, { object }) => ({
      ...batch,
      overview: batch.overview && {
        ...batch.overview,
        header: {
          ...batch.overview.header,
          vitals: [],
          sentence:
            object.name === said ? [{ type: "text", text: "Is stale" }] : [],
        },
      },
    });
    await openList(fake, "twigo://prod-eu/list/v1/configmaps");
    const [first, second] = rows();
    said = nameOf(first);
    const line = () =>
      within(
        screen.getByRole("complementary", { name: "ConfigMap details" }),
      ).queryByRole("group", { name: "Verdict" });
    fireEvent.click(first ?? document.body);
    await settle(8);
    arrives(fake, stale);
    await settle(8);
    expect(line()?.textContent).toBe("Is stale");
    fireEvent.click(second ?? document.body);
    await settle(1);
    expect(line()).not.toBeNull();
    await settle(8);
    arrives(fake, stale);
    await settle(8);
    expect(line()).toBeNull();
  });

  test("the details follow the Overview on every view, and the related objects only on their own", async () => {
    const fake = cluster();
    const parts = () => {
      const sent = fake.requests("object_set_parts");
      const last = sent[sent.length - 1];
      if (last) return last.parts;
      const opens = fake.requests("object_open");
      const open = opens[opens.length - 1];
      if (!open) throw new Error("no object opened");
      return open.parts;
    };
    await openList(fake);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(8);
    expect(parts()).toMatchObject({ overview: true, related: false });
    for (const [name, own] of [
      ["YAML", { manifest: true, related: false }],
      ["Events", { events: true, related: false }],
      ["Related", { related: true }],
    ] as const) {
      fireEvent.click(tab(name));
      await settle(4);
      expect(parts(), name).toMatchObject({ overview: true, ...own });
    }
  });

  test("the pill says the row's word until the object comes and the word the object printed once it has, which the YAML view shows alike", async () => {
    const fake = unanswered(cluster());
    const terminating: Edit = (batch) => ({
      ...batch,
      overview: batch.overview && {
        ...batch.overview,
        header: {
          ...batch.overview.header,
          printed: batch.overview.header.printed.map((cell) =>
            cell.column === "Status" ? { ...cell, value: "Terminating" } : cell,
          ),
        },
      },
    });
    await openList(fake);
    const running = rows().find(
      (row) =>
        row.querySelector('[data-column="Status"]')?.textContent === "Running",
    );
    fireEvent.click(running ?? document.body);
    const verdict = () =>
      within(shown()).getByRole("group", { name: "Verdict" }).textContent;
    await settle(1);
    expect(verdict()).toMatch(/^Running/);
    await settle(6);
    expect(verdict()).toMatch(/^Running/);
    arrives(fake, terminating);
    await settle(6);
    expect(verdict()).toMatch(/^Terminating/);
    fireEvent.click(tab("YAML"));
    await settle(4);
    expect(verdict()).toMatch(/^Terminating/);
  });

  test("the pill of a Deployment that is 4/4 and past its progress deadline takes the tone of the core's finding, and the list's row keeps the list's", async () => {
    const fake = unanswered(cluster());
    const stuck: Edit = (batch) => ({
      ...batch,
      overview: batch.overview && {
        header: {
          ...batch.overview.header,
          printed: batch.overview.header.printed.map((cell) =>
            cell.column === "Ready" ? { ...cell, value: "4/4" } : cell,
          ),
          sentence: [{ type: "text", text: "The rollout is stuck" }],
        },
        sections: [ROLLOUT_STUCK, ...batch.overview.sections],
      },
    });
    await openList(fake, "twigo://prod-eu/list/apps/v1/deployments");
    const healthy = rows().find((row) =>
      /^(\d+)\/\1$/.test(
        row.querySelector('[data-column="Ready"]')?.textContent ?? "",
      ),
    );
    expect(healthy).toBeDefined();
    expect(healthy?.hasAttribute("data-tone")).toBe(false);
    fireEvent.click(rows()[0] ?? document.body);
    const pill = () =>
      within(
        within(
          screen.getByRole("complementary", { name: "Deployment details" }),
        ).getByRole("group", { name: "Verdict" }),
      ).getByText(/^\d+\/\d+$/);
    await settle(1);
    expect(pill().className).not.toContain("text-error");
    await settle(8);
    expect(pill().className).not.toContain("text-error");
    arrives(fake, stuck);
    await settle(8);
    expect(pill().textContent).toBe("4/4");
    expect(pill().className).toContain("text-error");
  });

  test("the Events tab counts the object's warnings", async () => {
    await openList(withWarnings(2));
    fireEvent.click(rows()[0] ?? document.body);
    await settle();
    expect(tab("Events").textContent).toBe("Events2");
    expect(tab("Overview").textContent).toBe("Overview");
  });

  test("the details of a list behind another tab get no batch after the one they hold, and the coalesced one once the list shows", async () => {
    const fake = cluster();
    const uri = "twigo://prod-eu/list/apps/v1/deployments";
    const workbench = await openList(fake, uri);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(12);
    const object = fake.stream("object_open");
    object.holdUnacked();
    const overview = opened(object.request).overview;
    if (!overview) throw new Error("no overview");
    const ready = (value: string) =>
      objectBatch({
        overview: {
          ...overview,
          header: {
            ...overview.header,
            printed: overview.header.printed.map((cell) =>
              cell.column === "Ready" ? { ...cell, value } : cell,
            ),
          },
        },
      });
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/v1/pods");
    });
    await settle();
    act(() => {
      object.push(ready("10/40"));
    });
    await settle();
    const held = object.sent.length;
    for (const value of ["20/40", "30/40"]) {
      act(() => {
        object.push(ready(value));
      });
    }
    await settle();
    expect(object.sent).toHaveLength(held);

    act(() => {
      workbench.editors.activate(uri);
    });
    await settle();
    expect(object.sent).toHaveLength(held + 1);
    const aside = screen.getByRole("complementary", {
      name: "Deployment details",
    });
    expect(
      within(aside).getByRole("group", { name: "Verdict" }).textContent,
    ).toMatch(/^30\/40/);
  });
});

describe("in a narrow editor", () => {
  withScreenSize(800);

  test("the details slide over the list, which keeps the columns its own width leaves it, and keep no minimum width, so a narrow editor's 85 % bounds them", async () => {
    await openList(cluster());
    const own = [
      "",
      "Name",
      "Namespace",
      "Ready",
      "Status",
      "Restarts",
      "Age",
      "",
      "",
    ];
    expect(headers()).toEqual(own);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    expect(shown().className).toContain("absolute");
    expect(shown().style.minWidth).toBe("");
    expect(headers()).toEqual(own);
  });

  test("lying over the list, the details leave its rows no hover icons, which would mount unseen and ask the cluster for nobody", async () => {
    const fake = cluster();
    await openList(fake);
    const reviews = () => fake.requests("access_review").length;
    const other = rows()[2];
    if (!other) throw new Error("no rows");
    const unasked = reviews();
    fireEvent.pointerEnter(other);
    await settle(2);
    expect(hoverIcons(other).length).toBeGreaterThan(0);
    expect(reviews()).toBeGreaterThan(unasked);
    fireEvent.pointerLeave(other);
    await settle(1);

    fireEvent.click(rows()[0] ?? document.body);
    await settle(2);
    expect(shown().className).toContain("absolute");
    const before = reviews();
    for (const row of rows().slice(1, 6)) {
      fireEvent.pointerEnter(row);
      await settle(2);
      expect(hoverIcons(row)).toEqual([]);
      fireEvent.pointerLeave(row);
    }
    expect(reviews()).toBe(before);
  });

  test("before the object comes the header already says the row's word, in its tone", async () => {
    const script = scriptedPods(true);
    await openList(script.fake);
    act(() => {
      script.send(podsBatch({ "web-1": "CrashLoopBackOff" }, true));
    });
    await settle(1);
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    const verdict = within(
      within(shown()).getByRole("group", { name: "Verdict" }),
    );
    expect(verdict.getByText("CrashLoopBackOff").className).toContain(
      "text-error",
    );
  });

  test("before the object comes a printed duration reads as the row's cell does, counted from the moment the row was received", async () => {
    const script = scriptedPods(true);
    await openList(script.fake);
    const batch = podsBatch({ "web-1": "Running" }, true);
    act(() => {
      script.send({
        ...batch,
        columns: [
          ...(batch.columns ?? []),
          {
            name: "Restarts",
            kind: "string",
            priority: 0,
            printsDuration: true,
          },
        ],
        upserts: batch.upserts.map((each) => ({
          ...each,
          received: new Date(Date.now() - 8000).toISOString(),
          cells: [...each.cells, "19 (2m46s ago)"],
        })),
      });
    });
    await settle(1);
    const [row] = rows();
    if (!row) throw new Error("no rows");
    fireEvent.click(row);
    await settle(1);
    const standIn = within(shown()).getByText("Restarts", {
      selector: "dt",
    }).nextElementSibling;
    const cell = row.querySelector<HTMLElement>('[data-column="Restarts"]');
    if (!standIn || !cell) throw new Error("no Restarts");
    expect(within(standIn as HTMLElement).getByText("2m54s ago")).toBeTruthy();
    expect(within(cell).getByText("2m54s ago")).toBeTruthy();
    expect(standIn.textContent).not.toContain("2m46s");
  });

  test("before the object comes the row's CPU and Memory read as the grid prints them, and follow a poll", async () => {
    const script = scriptedPods(true);
    await openList(script.fake);
    const send = async (batch: Pushed<"list_subscribe">) => {
      act(() => {
        script.send(batch);
      });
      await settle(1);
    };
    await send(measuredBatch(206_115_138, 41_349_759, true));
    fireEvent.click(rows()[0] ?? document.body);
    await settle(1);
    const value = (label: string) =>
      within(shown()).getByText(label, { selector: "dt" }).nextElementSibling
        ?.textContent;
    expect(value("CPU")).toBe("207m");
    expect(value("Memory")).toBe("39Mi");

    await send(measuredBatch(1_500_000_000, 2 * 1024 * 1024 * 1024));
    expect(value("CPU")).toBe("1500m");
    expect(value("Memory")).toBe("2048Mi");

    await send(measuredBatch(null, null));
    expect(value("CPU")).toBe("–");
    expect(value("Memory")).toBe("–");
  });
});

test("once the object has come, the measures a poll brings to the selected row draw the inspector no more", async () => {
  const pending = testWorkbench(serving(createFake()));
  await vi.advanceTimersByTimeAsync(10);
  const workbench = await pending;
  workbench.keys.registry.register(KUBE_KEYS);
  const services = createServices(workbench);
  const uri = "twigo://prod-eu/list/v1/pods";
  const name = "payments-api-7f9c8d6b5-h8lbx";
  const selected: Selected = {
    gvr: { group: "", version: "v1", resource: "pods" },
    kind: "Pod",
    namespaced: true,
    columns: [{ name: "Name", kind: "string", priority: 0 }],
    row: {
      id: `prod-eu/payments/${name}`,
      created: null,
      received: "2026-11-16T12:00:00.000Z",
      generated: null,
      pods: null,
      why: null,
      cells: [name],
    },
  };
  services.selection.set(uri, selected);
  let commits = 0;
  render(
    <Profiler
      id="details"
      onRender={() => {
        commits++;
      }}
    >
      <Details
        uri={uri}
        selected={selected}
        space="prod-eu"
        services={services}
        docked
        onOpen={() => undefined}
        onClose={() => undefined}
      />
    </Profiler>,
    { wrapper: inWorkbench(workbench) },
  );
  await settle(12);
  expect(
    screen.getByRole("tablist", { name: "Views of the object" }),
  ).toBeTruthy();
  commits = 0;
  act(() => {
    services.selection.measure(uri, {
      ...selected.row,
      cells: [name],
    });
  });
  expect(commits).toBe(0);
});

test("while the object has not come, the stand-in draws what a poll brings to the selected row", async () => {
  const pending = testWorkbench(unanswered(serving(createFake())));
  await vi.advanceTimersByTimeAsync(10);
  const workbench = await pending;
  workbench.keys.registry.register(KUBE_KEYS);
  const services = createServices(workbench);
  const uri = "twigo://prod-eu/list/v1/pods";
  const name = "payments-api-7f9c8d6b5-h8lbx";
  const selected: Selected = {
    gvr: { group: "", version: "v1", resource: "pods" },
    kind: "Pod",
    namespaced: true,
    columns: [
      { name: "Name", kind: "string", priority: 0 },
      { name: "Status", kind: "string", priority: 0 },
    ],
    row: {
      id: `prod-eu/payments/${name}`,
      created: null,
      received: "2026-11-16T12:00:00.000Z",
      generated: null,
      pods: null,
      why: null,
      cells: [name, "Running"],
    },
  };
  services.selection.set(uri, selected);
  render(
    <Details
      uri={uri}
      selected={selected}
      space="prod-eu"
      services={services}
      docked
      onOpen={() => undefined}
      onClose={() => undefined}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  await settle(12);
  const status = () =>
    within(shown()).getByText("Status", { selector: "dt" }).nextElementSibling
      ?.textContent;
  expect(status()).toBe("Running");
  act(() => {
    services.selection.measure(uri, {
      ...selected.row,
      cells: [name, "Terminating"],
    });
  });
  await settle(2);
  expect(status()).toBe("Terminating");
});

test("while the object has not come, the stand-in leaves out the column the core joins and tones the Ready it stands for, in its pill as in its cell", async () => {
  const pending = testWorkbench(unanswered(serving(createFake())));
  await vi.advanceTimersByTimeAsync(10);
  const workbench = await pending;
  workbench.keys.registry.register(KUBE_KEYS);
  const services = createServices(workbench);
  const uri = "twigo://prod-eu/list/apps/v1/deployments";
  const selected: Selected = {
    gvr: { group: "apps", version: "v1", resource: "deployments" },
    kind: "Deployment",
    namespaced: true,
    columns: [
      { name: "Name", kind: "string", priority: 0 },
      { name: "Ready", kind: "string", priority: 0 },
      { name: "Health", kind: "health", priority: 1 },
    ],
    row: {
      id: "prod-eu/payments/checkout-api",
      created: null,
      received: "2026-11-16T12:00:00.000Z",
      generated: null,
      pods: null,
      why: null,
      cells: ["checkout-api", "3/5", "failing"],
    },
  };
  services.selection.set(uri, selected);
  render(
    <Details
      uri={uri}
      selected={selected}
      space="prod-eu"
      services={services}
      docked
      onOpen={() => undefined}
      onClose={() => undefined}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  await settle(12);
  const aside = screen.getByRole("complementary", {
    name: "Deployment details",
  });
  expect(within(aside).queryByText("Health", { selector: "dt" })).toBeNull();
  const ready = within(aside).getByText("Ready", {
    selector: "dt",
  }).nextElementSibling;
  expect(ready?.querySelector(".text-error")?.textContent).toBe("3/5");
  const pill = within(aside)
    .getAllByText("3/5")
    .find((node) => node.classList.contains("rounded-full"));
  expect(pill?.className).toContain("bg-error");
});

test("once the object has come with no finding yet, the pill keeps the tone of the row's health", async () => {
  const fake = unanswered(serving(createFake()));
  const pending = testWorkbench(fake);
  await vi.advanceTimersByTimeAsync(10);
  const workbench = await pending;
  workbench.keys.registry.register(KUBE_KEYS);
  const services = createServices(workbench);
  const uri = "twigo://prod-eu/list/apps/v1/deployments";
  const selected: Selected = {
    gvr: { group: "apps", version: "v1", resource: "deployments" },
    kind: "Deployment",
    namespaced: true,
    columns: [
      { name: "Name", kind: "string", priority: 0 },
      { name: "Ready", kind: "string", priority: 0 },
      { name: "Health", kind: "health", priority: 1 },
    ],
    row: {
      id: "prod-eu/payments/checkout-api",
      created: null,
      received: "2026-11-16T12:00:00.000Z",
      generated: null,
      pods: null,
      why: null,
      cells: ["checkout-api", "3/5", "failing"],
    },
  };
  services.selection.set(uri, selected);
  render(
    <Details
      uri={uri}
      selected={selected}
      space="prod-eu"
      services={services}
      docked
      onOpen={() => undefined}
      onClose={() => undefined}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  await settle(12);
  const pill = () =>
    within(screen.getByRole("complementary", { name: "Deployment details" }))
      .getAllByText("3/5")
      .find((node) => node.classList.contains("rounded-full"));
  expect(pill()?.className).toContain("bg-error");
  arrives(fake, (batch) => ({
    ...batch,
    overview: batch.overview && {
      ...batch.overview,
      header: {
        ...batch.overview.header,
        printed: batch.overview.header.printed.map((cell) =>
          cell.column === "Ready" ? { ...cell, value: "3/5" } : cell,
        ),
      },
    },
  }));
  await settle(8);
  expect(pill()?.className).toContain("bg-error");
});

const STOPPED_POD: Selected = {
  gvr: { group: "", version: "v1", resource: "pods" },
  kind: "Pod",
  namespaced: true,
  columns: [{ name: "Name", kind: "string", priority: 0 }],
  row: {
    id: "prod-eu/payments/payments-api-7f9c8d6b5-h8lbx",
    created: null,
    received: "2026-11-16T12:00:00.000Z",
    generated: null,
    pods: null,
    why: null,
    cells: ["payments-api-7f9c8d6b5-h8lbx"],
  },
};

const PANICKED = {
  code: "internal.panic",
  kind: "internal",
  message: "Twigo stopped this view on an internal error",
} as const;

async function stopped(after: boolean) {
  const fake = createFake();
  fake.reply("object_open", (open, stream) => {
    queueMicrotask(() => {
      if (after) stream.push(opened(open));
      stream.push(objectBatch({ status: { state: "error", error: PANICKED } }));
    });
    return fake.streams("object_open").length;
  });
  const workbench = await testWorkbench(fake);
  workbench.keys.registry.register(KUBE_KEYS);
  render(
    <Details
      uri="twigo://prod-eu/list/v1/pods"
      selected={STOPPED_POD}
      space="prod-eu"
      services={createServices(workbench)}
      docked
      onOpen={() => undefined}
      onClose={() => undefined}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  return fake;
}

test("an object that Twigo stopped before its overview came offers Reopen beside Report…, and Reopen subscribes it anew", async () => {
  const fake = await stopped(false);
  await settle(12);
  expect(within(shown()).getByText("This view stopped.")).toBeTruthy();
  expect(within(shown()).getByRole("button", { name: "Report…" })).toBeTruthy();
  const before = fake.streams("object_open").length;
  fireEvent.click(within(shown()).getByRole("button", { name: "Reopen" }));
  await settle(12);
  expect(fake.streams("object_open").length).toBeGreaterThan(before);
});

test("an object that Twigo stopped after its overview came offers Reopen too", async () => {
  const fake = await stopped(true);
  await settle(12);
  expect(within(shown()).getByText("This view stopped.")).toBeTruthy();
  const before = fake.streams("object_open").length;
  fireEvent.click(within(shown()).getByRole("button", { name: "Reopen" }));
  await settle(12);
  expect(fake.streams("object_open").length).toBeGreaterThan(before);
});

function scriptedPods(unread = false) {
  const fake = serving(createFake());
  fake.reply("list_subscribe", () => fake.streams("list_subscribe").length);
  if (unread) unanswered(fake);
  return {
    fake,
    send: (batch: Pushed<"list_subscribe">) => {
      fake.stream("list_subscribe").push(batch);
    },
  };
}

const STATUS_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
];

function podsBatch(
  statuses: Record<string, string>,
  first = false,
  total = Object.keys(statuses).length,
): Pushed<"list_subscribe"> {
  const pods = Object.entries(statuses).map(([name, status]) =>
    row(`prod-eu/default/${name}`, [name, status]),
  );
  return first
    ? firstBatch(STATUS_COLUMNS, pods, { total })
    : listBatch({ total, upserts: pods });
}

function measuredBatch(
  cpu: number | null,
  memory: number | null,
  first = false,
): Pushed<"list_subscribe"> {
  const pod = row("prod-eu/default/web-1", ["web-1", "Running", cpu, memory]);
  return first
    ? firstBatch(
        [
          ...STATUS_COLUMNS,
          { name: "CPU", kind: "cpu", priority: 0 },
          { name: "Memory", kind: "memory", priority: 0 },
        ],
        [pod],
        { metrics: "ready" },
      )
    : listBatch({ total: 1, upserts: [pod] });
}

function warning(index: number): ObjectEvent {
  return {
    type: "Warning",
    reason: "BackOff",
    message: `Back-off restarting failed container ${String(index)}`,
    source: "kubelet",
    count: 1,
    first: "2026-11-02T21:04:52Z",
    last: "2026-11-02T21:04:52Z",
    fieldPath: null,
  };
}

function withWarnings(count: number): FakeBackend {
  const added = Array.from({ length: count }, (_, index) => warning(index));
  return objects(cluster(), (batch) => ({
    ...batch,
    overview: batch.overview && {
      ...batch.overview,
      sections: batch.overview.sections.map((section) => ({
        ...section,
        blocks: section.blocks.map((block) =>
          block.type === "events"
            ? { ...block, events: [...added, ...block.events] }
            : block,
        ),
      })),
    },
  }));
}
