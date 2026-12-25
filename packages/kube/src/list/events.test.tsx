import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, listBatch, row } from "@twigo/protocol/testing";
import type { Column } from "@twigo/protocol";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../../test/cluster";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";

const screenSize = withScreenSize(1600);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const URI = "twigo://prod-eu/list/v1/events";

const text = (name: string, priority = 0): Column => ({
  name,
  kind: "string",
  priority,
});

const COLUMNS: readonly Column[] = [
  { ...text("Last Seen"), printsDuration: true },
  text("Namespace"),
  text("Type"),
  text("Reason"),
  text("Object"),
  text("Message"),
  text("Count", 1),
  text("Name", 1),
  { name: "Health", kind: "health", priority: 1 },
];

const event = (
  name: string,
  cells: {
    seen: string;
    type: "Normal" | "Warning";
    reason: string;
    object: string;
    count: string;
  },
) =>
  row(`prod-eu/payments/${name}`, [
    cells.seen,
    "payments",
    cells.type,
    cells.reason,
    cells.object,
    `${cells.reason} said`,
    cells.count,
    name,
    cells.type === "Warning" ? "pending" : "healthy",
  ]);

const EVENTS = [
  event("web-0.1", {
    seen: "51s",
    type: "Warning",
    reason: "BackOff",
    object: "pod/web-0",
    count: "221",
  }),
  event("web.2", {
    seen: "7m",
    type: "Normal",
    reason: "ScalingReplicaSet",
    object: "replicaset/web-6d5dd7d5cf",
    count: "1",
  }),
  event("db.3", {
    seen: "8m",
    type: "Normal",
    reason: "Provisioned",
    object: "database/orders",
    count: "1",
  }),
];

async function openEvents() {
  const fake = serving(createFake());
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(
        listBatch({
          total: EVENTS.length,
          columns: [...COLUMNS],
          window: { start: 0, items: EVENTS.map(({ id }) => id) },
          upserts: EVENTS,
          runs: [
            { of: "row", lined: true, count: 1 },
            { of: "row", lined: false, count: 2 },
          ],
          counts: [
            { value: "pending", count: 1 },
            { value: "healthy", count: 2 },
          ],
        }),
      );
    });
    return fake.streams("list_subscribe").length;
  });
  const workbench = await openList(fake, URI);
  return { fake, workbench };
}

const grid = () => screen.getByRole("grid", { name: "Events" });
const rows = () => within(grid()).getAllByRole("row").slice(1);
const cellOf = (at: number, column: string) =>
  rows()[at]?.querySelector(`[data-column="${column}"]`);
const textOf = (at: number, column: string) =>
  cellOf(at, column)?.textContent ?? "";
const click = async (at: number) => {
  act(() => {
    fireEvent.click(rows()[at] ?? document.body);
  });
  await settle();
};
const enter = async () => {
  act(() => {
    grid().focus();
  });
  fireEvent.keyDown(grid(), { code: "Enter", key: "Enter" });
  await settle();
};

test("a feed reads newest first: when, of what, where, why as many times as it was, and what was said, its types in the control", async () => {
  const { fake } = await openEvents();
  const newest = { column: "Last Seen", descending: false };
  const sorts = fake
    .streams("list_subscribe")
    .filter(({ request }) => request.annotated)
    .map(({ request }) => request.sort);
  expect(sorts).toEqual([newest]);
  expect(
    within(grid())
      .getAllByRole("columnheader")
      .map((header) => header.textContent)
      .filter(Boolean),
  ).toEqual(["Seen", "Object", "Namespace", "Reason", "Message"]);
  expect(textOf(0, "Reason")).toBe("BackOff ×221");
  expect(textOf(1, "Reason")).toBe("ScalingReplicaSet");
  expect(textOf(0, "Object").trim()).toBe("web-0");
  expect(
    within(rows()[1] ?? document.body)
      .getByRole("img")
      .getAttribute("aria-label"),
  ).toBe("ReplicaSet");
  expect(
    within(screen.getByRole("group", { name: "Rows by health" }))
      .getAllByRole("button")
      .map((button) => button.textContent.replace(/\d+/g, "").trim()),
  ).toEqual(["All", "Warnings", "Normal"]);
});

test("what a warning says stands out from what the rest say", async () => {
  await openEvents();
  const quiet = (at: number) =>
    cellOf(at, "Message")?.querySelector(".text-support") ?? null;
  expect(quiet(0)).toBeNull();
  expect(quiet(1)).not.toBeNull();
});

test("Enter and a double click open the object an event speaks of, and a click the event", async () => {
  const { workbench } = await openEvents();
  await click(1);
  expect(
    screen.getByRole("complementary", { name: "Event details" }),
  ).toBeDefined();
  expect(workbench.editors.active).toBe(URI);
  await enter();
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object/apps/v1/replicasets/payments/web-6d5dd7d5cf",
  );
  act(() => {
    workbench.editors.open(URI);
  });
  await settle();
  const [warning] = rows();
  if (!warning) throw new Error("no rows");
  act(() => {
    fireEvent.mouseDown(warning, { detail: 1 });
    fireEvent.click(warning, { detail: 1 });
    fireEvent.mouseDown(warning, { detail: 2 });
    fireEvent.click(warning, { detail: 2 });
    fireEvent.doubleClick(warning, { detail: 2 });
  });
  await settle();
  expect(workbench.editors.active).toBe(
    "twigo://prod-eu/object//v1/pods/payments/web-0",
  );
});

test("Enter on an event of a kind the cluster does not serve shows the event", async () => {
  const { workbench } = await openEvents();
  await click(2);
  const details = screen.getByRole("complementary", { name: "Event details" });
  fireEvent.keyDown(details, { code: "Escape", key: "Escape" });
  await settle();
  await enter();
  expect(workbench.editors.active).toBe(URI);
  expect(
    screen.getByRole("complementary", { name: "Event details" }),
  ).toBeDefined();
});

test("a narrow feed keeps when, of what and why, and a warning says its message on a line of its own", async () => {
  await openEvents();
  screenSize.resize(grid(), 600);
  await settle(2);
  expect(
    within(grid())
      .getAllByRole("columnheader")
      .map((header) => header.textContent)
      .filter(Boolean),
  ).toEqual(["Seen", "Object", "Reason"]);
  expect(rows()[0]?.textContent).toContain("BackOff said");
  expect(rows()[1]?.textContent).not.toContain("said");
});
