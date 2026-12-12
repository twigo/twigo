import { afterEach, expect, test, vi } from "vitest";
import type { ListBatch, PartState, ViewState } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { allReady, CASES, driveCase, settled } from "./case";
import { attentionRows } from "./home";
import { filters, LOW_POWER_MODE, open, sleep } from "./driver";
import { ListProbe, type Probe } from "./probe";

vi.mock("./driver", async (original) => {
  const actual = await original<typeof import("./driver")>();
  return {
    ...actual,
    open: vi.fn(actual.open),
    sleep: vi.fn(actual.sleep),
    filters: vi.fn(actual.filters),
  };
});

afterEach(() => {
  vi.restoreAllMocks();
});

function queued(count: number): PartState[] {
  return Array.from({ length: count }, (_, i) => ({
    part: { kind: "namespace", name: `scale-${String(i)}` },
    state: { state: "queued" },
    shown: false,
  }));
}

function batch(
  seq: number,
  unready?: PartState[],
  status: ViewState = { state: "ready" },
  count = 300,
): ListBatch {
  return {
    seq,
    view: 0,
    total: 0,
    columns: null,
    window: null,
    upserts: [],
    status,
    ...(unready && { parts: { count, unready, omitted: 100 } }),
    counts: null,
    groups: null,
    metrics: null,
  };
}

test("the parts are ready at the first batch after which none is unready, which a later one does not move", async () => {
  const list = new ListProbe();
  const ready = allReady(list, 120_000);
  list.record(1000, batch(1, queued(276)));
  list.record(2000, batch(2));
  expect(
    list.readyAt,
    "a batch without parts says nothing of them",
  ).toBeUndefined();
  list.record(4200, batch(3, []));
  expect(await ready).toBe(4200);
  list.record(5000, batch(4, queued(1)));
  list.record(6000, batch(5, []));
  expect(await allReady(list, 1)).toBe(4200);
});

test("the placeholder part of a list still connecting, and a batch that names no part, are never the parts ready", () => {
  const list = new ListProbe();
  list.record(49, batch(1, [], { state: "connecting" }, 1));
  expect(list.readyAt).toBeUndefined();
  list.record(1000, batch(2, queued(276), { state: "syncing", loaded: 0 }));
  list.record(2000, batch(3, [], { state: "ready" }, 0));
  expect(list.readyAt).toBeUndefined();
  list.record(4200, batch(4, []));
  expect(list.readyAt).toBe(4200);
});

test("parts that are not ready when the cap passes are told by their state", async () => {
  vi.useFakeTimers();
  try {
    const list = new ListProbe();
    const ready = allReady(list, 120_000);
    list.record(49, batch(1, [], { state: "connecting" }, 1));
    list.record(1000, batch(2, queued(276), { state: "syncing", loaded: 0 }));
    await vi.advanceTimersByTimeAsync(120_000);
    expect(await ready).toBeNull();
    expect(list.parts && settled(list.parts)).toEqual({
      count: 300,
      omitted: 100,
      unready: { queued: 276 },
    });
  } finally {
    vi.useRealTimers();
  }
});

test("every case asks for Low Power Mode before it opens the list, and goes on where it is off", async () => {
  const opened = new Error("the list was opened");
  const probe = {
    next: () => {
      throw opened;
    },
  } as unknown as Probe;
  const steps = {
    space: "kind-bench",
    openedAt: 0,
    steady: () => Promise.resolve(),
    visible: () => Promise.resolve(),
  };
  for (const name of [
    "five",
    "reader-30",
    "reader-100",
    "reader-300",
    "deployments",
  ]) {
    await expect(
      driveCase({} as unknown as Workbench, probe, {
        ...steps,
        name,
        lowPowerMode: () => Promise.resolve(true),
      }),
    ).rejects.toThrow(LOW_POWER_MODE);
    await expect(
      driveCase({} as unknown as Workbench, probe, {
        ...steps,
        name,
        lowPowerMode: () => Promise.resolve(false),
      }),
    ).rejects.toBe(opened);
  }
  await expect(
    driveCase({} as unknown as Workbench, probe, {
      ...steps,
      name: "home",
      lowPowerMode: () => Promise.resolve(true),
    }),
  ).rejects.toThrow(LOW_POWER_MODE);
});

const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };

async function drivenSteps(name: string, clicked: number, now: number) {
  const list = new ListProbe();
  list.record(4500, { ...batch(1, []), total: 5692 });
  const steps: string[] = [];
  vi.mocked(open).mockResolvedValueOnce({
    list,
    clicked,
    firstPaintMs: 410,
    firstRowsAt: 8000,
  });
  vi.mocked(sleep).mockImplementation((ms) => {
    steps.push(`sleep ${String(ms)}`);
    return Promise.resolve();
  });
  vi.mocked(filters).mockImplementation(() => {
    steps.push("filter");
    return Promise.resolve({
      filterMs: [],
      clearMs: [],
      filterError: null,
      clearError: null,
    });
  });
  vi.spyOn(performance, "now").mockReturnValue(now);
  const workbench = {} as unknown as Workbench;
  const probe = {} as unknown as Probe;
  const results = await driveCase(workbench, probe, {
    name,
    space: "kind-bench",
    openedAt: 0,
    steady: () => {
      steps.push("steady");
      return Promise.resolve();
    },
    visible: () => {
      steps.push("visible");
      return Promise.resolve();
    },
    lowPowerMode: () => Promise.resolve(false),
  });
  return { results, steps, opened: vi.mocked(open).mock.lastCall };
}

test("the deployments case opens the Deployments list of the space's scope, and holds it until the home's upstreams are gone before it says it is settled", async () => {
  const { results, steps, opened } = await drivenSteps(
    "deployments",
    1_000,
    11_000,
  );
  expect(opened?.slice(2)).toEqual(["kind-bench", undefined, DEPLOYMENTS]);
  expect(steps).toEqual([
    "sleep 55000",
    "steady",
    "sleep 25000",
    "visible",
    "sleep 30000",
  ]);
  expect(results).toMatchObject({
    rows: 5692,
    firstPaintMs: 410,
    readyMs: 3500,
    filter: null,
  });
});

test("a list that waited out the home's upstreams already needs no more time, and no other case waits for them", async () => {
  const late = await drivenSteps("deployments", 1_000, 90_000);
  expect(late.steps[0], "no negative sleep").toBe("sleep 0");
  vi.restoreAllMocks();
  const pods = await drivenSteps("reader-30", 1_000, 11_000);
  expect(pods.opened?.slice(2)).toEqual(["kind-bench", undefined, undefined]);
  expect(pods.steps).toEqual([
    "steady",
    "sleep 25000",
    "visible",
    "sleep 30000",
  ]);
  vi.restoreAllMocks();
  const five = await drivenSteps("five", 1_000, 11_000);
  expect(five.steps).toEqual([
    "filter",
    "steady",
    "sleep 25000",
    "visible",
    "sleep 30000",
  ]);
});

test("the harness runs the cases the driver knows, in one list", () => {
  const script = readFileSync(
    join(import.meta.dirname, "../../../bench/harness.sh"),
    "utf8",
  );
  const listed = /^CASES="([^"]*)"$/m.exec(script)?.[1]?.split(" ");
  expect(listed).toEqual(Object.keys(CASES));
});

function attention(...children: HTMLElement[]): HTMLElement {
  const section = document.createElement("section");
  section.setAttribute("aria-label", "Needs attention");
  const heading = document.createElement("h2");
  heading.textContent = "Needs attention";
  section.append(heading, ...children);
  document.body.append(section);
  return section;
}

function element(tag: string, text?: string): HTMLElement {
  const created = document.createElement(tag);
  if (text) created.textContent = text;
  return created;
}

test("the home's Needs attention is painted at its first rows, or at its words that nothing needs it, and not before", () => {
  try {
    expect(attentionRows(), "no section yet").toBeUndefined();
    const section = attention();
    expect(attentionRows(), "the heading alone").toBeUndefined();
    section.append(element("p", "Nothing needs attention."));
    expect(attentionRows()).toBe(0);
    section.replaceChildren(element("h2", "Needs attention"), element("ul"));
    section.querySelector("ul")?.append(element("li"), element("li"));
    expect(attentionRows()).toBe(2);
  } finally {
    document.body.replaceChildren();
  }
});

test("the home case times its Needs attention from the space's opening, holds the home until the harness's samples fall 45 to 55 s after it, and reports what was drawn", async () => {
  vi.spyOn(performance, "now").mockReturnValue(20_000);
  const steps: string[] = [];
  vi.mocked(sleep).mockImplementation((ms) => {
    steps.push(`sleep ${String(ms)}`);
    return Promise.resolve();
  });
  const section = attention();
  let frames = 0;
  vi.stubGlobal("requestAnimationFrame", (draw: FrameRequestCallback) => {
    frames++;
    if (frames === 3) {
      section.append(element("p", "Nothing needs attention."));
    }
    setTimeout(() => {
      draw(frames * 16);
    }, 0);
    return frames;
  });
  try {
    const results = await driveCase(
      {} as unknown as Workbench,
      {} as unknown as Probe,
      {
        name: "home",
        space: "kind-bench",
        openedAt: 2_000,
        steady: () => {
          steps.push("steady");
          return Promise.resolve();
        },
        visible: () => {
          steps.push("visible");
          return Promise.resolve();
        },
        lowPowerMode: () => Promise.resolve(false),
      },
    );
    expect(results).toEqual({ attentionMs: 18_000, items: 0 });
    expect(steps).toEqual([
      "sleep 17000",
      "steady",
      "sleep 25000",
      "visible",
      "sleep 30000",
    ]);
    expect(frames, "not at the heading alone").toBe(3);
  } finally {
    vi.unstubAllGlobals();
    document.body.replaceChildren();
  }
});
