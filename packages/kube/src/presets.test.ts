import { expect, test } from "vitest";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { StateStore } from "@twigo/workbench";
import { NODES, PODS } from "./kinds";
import { groupedBy, ListPresets } from "./presets";

const KEY = "list//pods";

function storing(app: Readonly<Record<string, string>>): FakeBackend {
  const fake = createFake();
  fake.reply("state_load", { app: { ...app }, spaces: {} });
  return fake;
}

function written(fake: FakeBackend): Record<string, string> {
  const app = new Map<string, string>();
  for (const entries of fake.requests("state_set")) {
    for (const { key, value } of entries) {
      if (value === null) app.delete(key);
      else app.set(key, value);
    }
  }
  return Object.fromEntries(app);
}

async function presets(fake: FakeBackend) {
  const state = await StateStore.load(fake, () => undefined);
  return { presets: new ListPresets(state), state };
}

test("columns, widths and grouping join the stored preset and come back in the next window", async () => {
  const fake = storing({
    [KEY]: JSON.stringify({
      version: 1,
      value: { columns: { IP: true }, widths: {} },
    }),
  });
  const first = await presets(fake);
  expect(first.presets.get(PODS).columns).toEqual({ IP: true });
  first.presets.showColumn(PODS, "Node", true);
  first.presets.resize(PODS, "Name", 311.6);
  first.presets.groupBy(PODS, "Namespace");

  await first.state.settled();
  const next = await presets(storing(written(fake)));
  expect(next.presets.get(PODS)).toEqual({
    columns: { IP: true, Node: true },
    widths: { Name: 312 },
    group: "Namespace",
  });
});

test("pods group by workload until the person chooses, and no grouping is a choice", async () => {
  const fake = storing({});
  const first = await presets(fake);
  expect(groupedBy(PODS, first.presets.get(PODS))).toBe("Workload");
  expect(groupedBy(NODES, first.presets.get(NODES))).toBeUndefined();
  first.presets.groupBy(PODS, undefined);
  await first.state.settled();
  const next = await presets(storing(written(fake)));
  expect(groupedBy(PODS, next.presets.get(PODS))).toBeUndefined();
  next.presets.groupBy(PODS, "Node");
  expect(groupedBy(PODS, next.presets.get(PODS))).toBe("Node");
});

test("stored values that do not fit read as none, field by field", async () => {
  const fake = storing({
    [KEY]: JSON.stringify({
      version: 1,
      value: {
        columns: { IP: "yes" },
        widths: { Name: -1 },
        group: "Namespace",
      },
    }),
  });
  expect((await presets(fake)).presets.get(PODS)).toEqual({
    columns: {},
    widths: {},
    group: "Namespace",
  });
});
