import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, listBatch, podRow } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { METERED_POD_COLUMNS, serving } from "../../test/cluster";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";

withScreenSize(1600);

beforeEach(() => {
  vi.useFakeTimers();
  document.body.style.fontSize = "16px";
});

afterEach(() => {
  cleanup();
  document.body.style.fontSize = "";
  vi.clearAllTimers();
  vi.useRealTimers();
});

const named = (length: number) => {
  const row = podRow("a".repeat(length), { namespace: "auth" });
  return listBatch({
    total: 1,
    columns: [...METERED_POD_COLUMNS],
    window: { start: 0, items: [row.id] },
    upserts: [row],
    runs: [{ of: "row", lined: false, count: 1 }],
  });
};

const nameTrack = () =>
  screen
    .getAllByRole("row")[0]
    ?.style.gridTemplateColumns.match(/^\S+ (minmax\([^)]*\)|\S+)/)?.[1];

test("the name column is as wide as the names seen ask, up to its most, and shrinks only as the query changes", async () => {
  const fake = serving(createFake());
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(named(30));
    });
    return fake.streams("list_subscribe").length;
  });
  fake.reply("list_set_view", () => null);
  fake.reply("list_set_window", () => null);
  await openList(fake);
  expect(nameTrack()).toBe("minmax(160px, 256px)");
  const list = fake.stream("list_subscribe");
  act(() => {
    list.push(named(60));
  });
  await settle(2);
  expect(nameTrack()).toBe("minmax(160px, 340px)");
  act(() => {
    list.push(named(3));
  });
  await settle(2);
  expect(nameTrack()).toBe("minmax(160px, 340px)");
  fireEvent.change(screen.getByRole("textbox", { name: "Filter rows" }), {
    target: { value: "aaa" },
  });
  await settle(8);
  act(() => {
    list.push(named(3));
  });
  await settle(2);
  expect(nameTrack()).toBe("minmax(160px, 200px)");
});

test("a column of texts grows to its longest within its most, a short one not at all", async () => {
  const fake = serving(createFake());
  const row = podRow("api", { namespace: "n".repeat(40) });
  fake.reply("list_subscribe", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(
        listBatch({
          total: 1,
          columns: [...METERED_POD_COLUMNS],
          window: { start: 0, items: [row.id] },
          upserts: [row],
          runs: [{ of: "row", lined: false, count: 1 }],
        }),
      );
    });
    return fake.streams("list_subscribe").length;
  });
  fake.reply("list_set_view", () => null);
  fake.reply("list_set_window", () => null);
  await openList(fake);
  const tracks = screen.getAllByRole("row")[0]?.style.gridTemplateColumns;
  expect(tracks).toContain("minmax(120px, 336px) 56px 168px");
});
