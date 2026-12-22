import { Box } from "lucide-react";
import { expect, test } from "vitest";
import type { Place, PlaceGroup } from "../views/registry";
import {
  NONE_STAYING,
  placeRows,
  stayingPlaces,
  type Staying,
} from "./placeRows";

const place = (uri: string, total?: number): Place => ({
  uri,
  label: uri,
  icon: Box,
  ...(total !== undefined && { numbers: { total } }),
});

const rows = (
  groups: readonly PlaceGroup[],
  {
    active,
    staying = NONE_STAYING,
    shown = [],
  }: { active?: string; staying?: Staying; shown?: string[] } = {},
) =>
  placeRows(groups, {
    active,
    staying,
    showsEmpty: (group) => shown.includes(group),
  });

const stay = (
  groups: readonly PlaceGroup[],
  {
    active,
    pointed = false,
    before = NONE_STAYING,
  }: { active?: string; pointed?: boolean; before?: Staying } = {},
) => stayingPlaces(groups, { active, pointed, before });

/** One line a row: what it is, what it is called and what it holds. */
const lines = (found: ReturnType<typeof rows>) =>
  found.map((row) => {
    if (row.kind === "place") return `${row.parent ?? "-"} ${row.address}`;
    const failing =
      !row.open && row.numbers ? ` ${String(row.numbers.marked?.count)}` : "";
    const empty =
      row.kind === "caption" && row.open && row.empty
        ? ` ${String(row.empty.count)}${row.empty.shown ? " shown" : ""}`
        : "";
    return `${row.kind} ${row.label} ${row.open ? "open" : "folded"}${failing}${empty}`;
  });

const failing = (count: number) => ({
  marked: { tone: "error", count, word: "failing" } as const,
});

const CUSTOM: PlaceGroup = {
  id: "custom",
  caption: "Custom",
  places: [place("tasks")],
  groups: [
    {
      id: "custom/batch.io",
      caption: "batch.io",
      places: [place("jobs")],
    },
    {
      id: "custom/x.io",
      caption: "x.io",
      open: false,
      numbers: failing(2),
      places: [place("widgets")],
    },
  ],
};

test("a group with no caption gives its places by themselves, a caption's groups come before its places, and what is folded says how many fail", () => {
  const found = rows([
    { id: "home", places: [place("home")] },
    CUSTOM,
    {
      id: "storage",
      caption: "Storage",
      open: false,
      numbers: failing(1),
      places: [place("claims")],
    },
  ]);
  expect(lines(found)).toEqual([
    "- home",
    "caption Custom open",
    "group batch.io open",
    "custom/batch.io jobs",
    "group x.io folded 2",
    "custom tasks",
    "caption Storage folded 1",
  ]);
  expect(found[2]).toMatchObject({ parent: "custom", letter: "B" });
});

const WORKLOADS: PlaceGroup = {
  id: "workloads",
  caption: "Workloads",
  foldsEmpty: true,
  places: [
    place("pods", 3),
    place("jobs", 0),
    place("cronjobs", 0),
    place("daemonsets"),
  ],
};

test("a group that folds empty places leaves out those that count nothing, but not the active one or one not yet counted", () => {
  expect(lines(rows([WORKLOADS], { active: "cronjobs" }))).toEqual([
    "caption Workloads open 1",
    "workloads pods",
    "workloads cronjobs",
    "workloads daemonsets",
  ]);
});

test("asked to show them, it shows every place and counts those that count nothing", () => {
  expect(lines(rows([WORKLOADS], { shown: ["workloads"] }))).toEqual([
    "caption Workloads open 2 shown",
    "workloads pods",
    "workloads jobs",
    "workloads cronjobs",
    "workloads daemonsets",
  ]);
});

/** The rows of Workloads once its places count what `totals` say, with those that stay from before. */
const then = (staying: Staying, totals: Readonly<Record<string, number>>) =>
  lines(
    rows(
      [
        {
          ...WORKLOADS,
          places: Object.entries(totals).map(([uri, total]) =>
            place(uri, total),
          ),
        },
      ],
      { staying },
    ),
  ).slice(1);

test("a place that had something or was open stays at nothing until it is forgotten", () => {
  const before = [{ ...WORKLOADS, places: [place("jobs", 2), place("b", 0)] }];
  const staying = stay(before, { active: "b" });
  expect(then(staying, { jobs: 0, b: 0 })).toEqual([
    "workloads jobs",
    "workloads b",
  ]);
  expect(then(NONE_STAYING, { jobs: 0, b: 0 })).toEqual([]);
  expect(stay(before, { before: staying })).toBe(staying);
});

test("a place that shows before its own number comes stays at nothing only while the pointer is over the list", () => {
  const before: PlaceGroup = {
    ...WORKLOADS,
    places: [
      place("jobs"),
      { ...place("pods"), numbers: { total: 2, stale: true } },
      place("cronjobs", 0),
    ],
  };
  const totals = { jobs: 0, pods: 0, cronjobs: 0 };
  expect(then(stay([before]), totals)).toEqual([]);
  const pointed = stay([before], { pointed: true });
  expect(pointed.kept.size).toBe(0);
  expect(then(pointed, totals)).toEqual(["workloads jobs", "workloads pods"]);
  expect(stay([{ ...before, open: false }], { pointed: true })).toBe(
    NONE_STAYING,
  );
});

test("a pinned list and its kind are two rows of one address", () => {
  const ids = rows([
    { id: "pinned", places: [place("pods")] },
    { id: "workloads", places: [place("pods")] },
  ]).map((row) => row.id);
  expect(new Set(ids).size).toBe(2);
});
