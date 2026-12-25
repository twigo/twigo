import { expect, test, vi } from "vitest";
import type { ListBatch } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import {
  answer,
  cursorRow,
  filters,
  keys,
  listOf,
  open,
  podsUri,
  shownSort,
  shows,
  topRows,
  touch,
} from "./driver";
import { ListProbe, type Probe } from "./probe";

function table(rows: (readonly [string, string] | null)[]): HTMLElement {
  const grid = document.createElement("div");
  grid.setAttribute("role", "grid");
  grid.innerHTML = `<div role="row" aria-rowindex="1">${[
    "Name",
    "Namespace",
    "Status",
  ]
    .map(
      (name) =>
        `<div role="columnheader" aria-sort="none"><button type="button">${name}</button></div>`,
    )
    .join("")}</div>`;
  rows.forEach((row, index) => {
    const element = document.createElement("div");
    element.setAttribute("role", "row");
    element.setAttribute("aria-rowindex", String(index + 2));
    element.innerHTML = row
      ? `<div role="gridcell"></div><div role="gridcell" data-column="Name">${row[0]}</div><div role="gridcell" data-column="Namespace">${row[1]}</div><div role="gridcell" data-column="Status">Running</div><div role="gridcell"></div>`
      : "<div><span></span></div>";
    grid.append(element);
  });
  return grid;
}

test("the pods' address encodes the space's id, which a context's name may fill with characters an address reserves", () => {
  expect(podsUri("kind-bench")).toBe("twigo://kind-bench/list/v1/pods");
  expect(podsUri("kind-bench", ["scale-008", "scale-009"])).toBe(
    "twigo://kind-bench/list/v1/pods?ns=scale-008%2Cscale-009",
  );
  expect(podsUri("arn:aws:eks:eu-west-1:1:cluster/prod")).toBe(
    "twigo://arn%3Aaws%3Aeks%3Aeu-west-1%3A1%3Acluster%2Fprod/list/v1/pods",
  );
});

test("a list of another resource is addressed by its group and found on screen by its own name", async () => {
  const deployments = { group: "apps", version: "v1", resource: "deployments" };
  expect(listOf("kind-bench", deployments)).toBe(
    "twigo://kind-bench/list/apps/v1/deployments",
  );
  document.body.innerHTML =
    '<div role="grid" aria-label="Pods"><div role="row" aria-rowindex="2"><div role="gridcell" data-column="Name">api-1</div></div></div><div role="grid" aria-label="Deployments"></div>';
  const opened: string[] = [];
  const workbench = {
    editors: {
      open: (uri: string) => {
        opened.push(uri);
      },
    },
  } as unknown as Workbench;
  const probe = {
    next: () => Promise.resolve(new ListProbe()),
  } as unknown as Probe;
  let frames = 0;
  vi.stubGlobal("requestAnimationFrame", (draw: FrameRequestCallback) => {
    frames++;
    if (frames === 3) {
      const row = document.createElement("div");
      row.setAttribute("role", "row");
      row.setAttribute("aria-rowindex", "2");
      const cell = document.createElement("div");
      cell.setAttribute("role", "gridcell");
      cell.setAttribute("data-column", "Name");
      cell.textContent = "checkout-api";
      row.append(cell);
      document.querySelector('[aria-label="Deployments"]')?.append(row);
    }
    setTimeout(() => {
      draw(frames * 16);
    }, 0);
    return frames;
  });
  try {
    await open(workbench, probe, "kind-bench", undefined, deployments);
    expect(opened).toEqual(["twigo://kind-bench/list/apps/v1/deployments"]);
    expect(
      frames,
      "the pods' rows on screen are not the Deployments' first rows",
    ).toBeGreaterThanOrEqual(3);
  } finally {
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  }
});

test("a header's sort is read from the column header around its button", () => {
  const button = table([]).querySelector("button");
  button?.parentElement?.setAttribute("aria-sort", "descending");
  expect(button && shownSort(button)).toBe("descending");
});

test("the screen shows the rows only once every one of them is in place", () => {
  const expected = ["payments/api-2", "payments/api-1", "web/api-3"];
  expect(
    shows(
      table([
        ["api-2", "payments"],
        ["api-2", "web"],
        ["api-1", "payments"],
      ]),
      expected,
    ),
  ).toBe(false);
  expect(
    shows(
      table([["api-2", "payments"], ["api-1", "payments"], null]),
      expected,
    ),
  ).toBe(false);
  expect(
    shows(
      table([
        ["api-2", "payments"],
        ["api-1", "payments"],
        ["api-3", "web"],
        ["api-4", "web"],
      ]),
      expected,
    ),
  ).toBe(true);
});

test("the list's first rows are named as the screen's are, once its window starts at the top", () => {
  const list = new ListProbe();
  list.record(0, {
    seq: 1,
    view: 0,
    total: 2,
    columns: [
      { name: "Name", kind: "string", priority: 0 },
      { name: "Namespace", kind: "string", priority: 0 },
    ],
    window: { start: 0, items: ["b", "a"] },
    upserts: [
      {
        id: "a",
        created: null,
        received: "2026-11-16T12:00:00.000Z",
        generated: null,
        pods: null,
        why: null,
        cells: ["api-1", "payments"],
      },
      {
        id: "b",
        created: null,
        received: "2026-11-16T12:00:00.000Z",
        generated: null,
        pods: null,
        why: null,
        cells: ["api-2", "payments"],
      },
    ],
    status: { state: "ready" },
    counts: null,
    groups: [],
    runs: null,
    largest: null,
    metrics: null,
  });
  expect(topRows(list)).toEqual(["payments/api-2", "payments/api-1"]);
  list.record(1, {
    seq: 2,
    view: 0,
    total: 2,
    columns: null,
    window: { start: 1, items: ["a", "b"] },
    upserts: [],
    status: { state: "ready" },
    counts: null,
    groups: [],
    runs: null,
    largest: null,
    metrics: null,
  });
  expect(topRows(list)).toBeUndefined();
});

test("a key is painted once the cursor's row is on screen with its data, whichever row that is", () => {
  const grid = table([["api-1", "payments"], ["api-2", "payments"], null]);
  const rows = [...grid.querySelectorAll<HTMLElement>('[role="row"]')];
  const place = (row: HTMLElement | undefined, top: number, bottom: number) => {
    if (row) row.getBoundingClientRect = () => ({ top, bottom }) as DOMRect;
  };
  grid.getBoundingClientRect = () => ({ top: 0, bottom: 100 }) as DOMRect;
  place(rows[0], 0, 20);
  place(rows[1], 20, 40);
  place(rows[2], 40, 60);
  place(rows[3], 400, 420);
  expect(cursorRow(grid), "no row has the cursor").toBeUndefined();
  rows[1]?.setAttribute("data-cursor", "");
  expect(cursorRow(grid)).toBe(2);
  rows[1]?.removeAttribute("data-cursor");
  rows[3]?.setAttribute("data-cursor", "");
  expect(cursorRow(grid), "a row still waiting for its data").toBeUndefined();
  rows[3]?.removeAttribute("data-cursor");
  rows[2]?.setAttribute("data-cursor", "");
  place(rows[2], 400, 420);
  expect(cursorRow(grid), "a row below the screen").toBeUndefined();
});

function listed(view: number, items: string[]): ListBatch {
  return {
    seq: view + 1,
    view,
    total: 2,
    columns: [
      { name: "Name", kind: "string", priority: 0 },
      { name: "Namespace", kind: "string", priority: 0 },
    ],
    window: { start: 0, items },
    upserts: ["a", "b"].map((id) => ({
      id,
      created: null,
      received: "2026-11-16T12:00:00.000Z",
      generated: null,
      pods: null,
      why: null,
      cells: [`api-${id}`, "payments"],
    })),
    status: { state: "ready" },
    counts: null,
    groups: [],
    runs: null,
    largest: null,
    metrics: null,
  };
}

test("a sort is answered by the batch that names its view, not by the rows an earlier view still sends", async () => {
  vi.useFakeTimers();
  try {
    const list = new ListProbe();
    list.record(0, listed(0, ["a", "b"]));
    let answered: string[] | undefined;
    const waiting = answer(list, 1, "rows").then((rows) => {
      answered = rows;
    });
    list.record(1, listed(0, ["b", "a"]));
    await vi.advanceTimersByTimeAsync(0);
    expect(answered, "the old view's churn").toBeUndefined();
    list.record(2, listed(1, ["b", "a"]));
    await waiting;
    expect(answered).toEqual(["payments/api-b", "payments/api-a"]);
  } finally {
    vi.useRealTimers();
  }
});

test("a view the list answered already is answered at once, and one it never answers times out", async () => {
  vi.useFakeTimers();
  try {
    const list = new ListProbe();
    list.record(0, listed(2, ["a", "b"]));
    await expect(answer(list, 1, "rows")).resolves.toEqual([
      "payments/api-a",
      "payments/api-b",
    ]);
    const never = expect(answer(list, 3, "rows of view 3")).rejects.toThrow(
      "no rows of view 3 within 5000 ms",
    );
    await vi.advanceTimersByTimeAsync(5000);
    await never;
  } finally {
    vi.useRealTimers();
  }
});

test("a key or a filter that cannot run is told in its own row, and the rest still run", async () => {
  vi.useFakeTimers();
  document.body.innerHTML =
    '<div role="grid" aria-label="Pods" tabindex="0"></div>';
  try {
    const refused = {
      keys: { lookup: () => ({}) },
      commands: { enabled: () => false, execute: () => undefined },
    } as unknown as Workbench;
    const pressed = keys(refused);
    await vi.advanceTimersByTimeAsync(300);
    expect(await pressed).toEqual({
      last: [],
      first: [],
      lastError: "list.focusLast is not enabled with the pod list focused",
      firstError: null,
    });
    expect(await filters(refused, new ListProbe(), "scale-000")).toEqual({
      filterMs: [],
      clearMs: [],
      filterError: "list.find is not enabled with the pod list focused",
      clearError: null,
    });
  } finally {
    vi.useRealTimers();
    document.body.innerHTML = "";
  }
});

test("the list is left as it was found: the filter empty, and the focus back where it was", async () => {
  vi.useFakeTimers();
  document.body.innerHTML =
    '<button id="before">before</button><div role="grid" aria-label="Pods" tabindex="0"></div>';
  const before = document.getElementById("before");
  before?.focus();
  try {
    const workbench = {
      keys: { lookup: () => ({}) },
      commands: {
        enabled: () => true,
        execute: (command: string) => {
          if (command !== "list.find") return;
          const input = document.createElement("input");
          input.setAttribute("aria-label", "Filter rows");
          document.body.append(input);
          input.focus();
        },
      },
    } as unknown as Workbench;
    const touched = touch(workbench, new ListProbe());
    await vi.advanceTimersByTimeAsync(20_000);
    const { keys, filter } = await touched;
    expect(keys.lastError).toMatch(/^no row that list.focusLast moves to/);
    expect(filter.filterError).toMatch(/^no view filtered by "scale-000"/);
    expect(document.querySelector("input")?.value).toBe("");
    expect(document.activeElement).toBe(before);
  } finally {
    vi.useRealTimers();
    document.body.innerHTML = "";
  }
});
