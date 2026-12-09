import { expect, test, vi } from "vitest";
import type { ListBatch, PartState, ViewState } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import { allReady, driveCase, settled } from "./case";
import { LOW_POWER_MODE } from "./driver";
import { ListProbe, type Probe } from "./probe";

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
    steady: () => Promise.resolve(),
    visible: () => Promise.resolve(),
  };
  for (const name of ["five", "reader-30", "reader-100", "reader-300"]) {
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
});
