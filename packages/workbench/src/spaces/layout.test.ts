import * as v from "valibot";
import { expect, test } from "vitest";
import { LAYOUT } from "./layout";

const group = (id: string, views: string[] = []) => ({ id, views });

const FULL = {
  grid: {
    root: {
      type: "branch",
      data: [
        {
          type: "leaf",
          data: {
            ...group("1", ["a"]),
            activeView: "a",
            locked: "no-drop-target",
            headerPosition: "bottom",
            constraints: { minimumWidth: 100 },
            tabGroups: [
              { id: "t", collapsed: false, panelIds: ["a"], color: "blue" },
            ],
            future: true,
          },
          size: 50,
          visible: true,
        },
        { type: "branch", data: [], size: 50 },
      ],
      size: 100,
    },
    width: 800,
    height: 600,
    orientation: "VERTICAL",
  },
  panels: {
    a: { id: "a", renderer: "always", params: { uri: "a" }, pinned: true },
  },
  activeGroup: "1",
  floatingGroups: [
    { data: group("2"), position: { width: 1, height: 2, top: 3, right: 4 } },
  ],
  popoutGroups: [{ data: group("3"), position: null, url: "/popout.html" }],
  edgeGroups: { left: { size: 200, visible: true, group: group("4") } },
  next: { added: "later" },
};

test("a layout with every part dockview serializes reads whole, fields it does not know included", () => {
  const read = v.safeParse(LAYOUT, FULL);
  expect(read.success).toBe(true);
  expect(read.output).toStrictEqual(FULL);
});

const leaf = (data: object) => ({
  ...FULL.grid,
  root: { type: "branch", data: [{ type: "leaf", data, size: 1 }], size: 1 },
});

test.each([
  [
    "a tab group with no collapsed",
    { grid: leaf({ ...group("1"), tabGroups: [{ id: "t", panelIds: [] }] }) },
  ],
  [
    "a floating group with no position",
    { floatingGroups: [{ data: group("2") }] },
  ],
  [
    "a popout group whose position is no box",
    { popoutGroups: [{ data: group("3"), position: 3 }] },
  ],
  ["an edge group with no size", { edgeGroups: { left: { visible: true } } }],
])("%s is no layout", (_, damage) => {
  expect(v.safeParse(LAYOUT, { ...FULL, ...damage }).success).toBe(false);
});
