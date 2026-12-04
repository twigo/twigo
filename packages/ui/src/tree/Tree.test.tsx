import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterAll, afterEach, beforeAll, expect, test, vi } from "vitest";
import type { ListController } from "../lib/list";
import { Tree, type TreeRow } from "./Tree";

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

afterAll(() => {
  Reflect.deleteProperty(Element.prototype, "scrollIntoView");
});

afterEach(cleanup);

const ROWS: readonly TreeRow[] = [
  { id: "heading", depth: 0, label: "Pinned", heading: true },
  { id: "failing", depth: 0, label: "Failing pods" },
  { id: "workloads", depth: 0, label: "Workloads", open: true },
  { id: "pods", parent: "workloads", depth: 1, label: "Pods" },
  { id: "config", depth: 0, label: "Config", open: false },
];

function tree() {
  const onOpen = vi.fn();
  const onToggle = vi.fn();
  let controller: ListController | undefined;
  render(
    <Tree
      label="Resources"
      rows={ROWS}
      onOpen={onOpen}
      onToggle={onToggle}
      register={(_, registered) => {
        controller = registered;
        return () => undefined;
      }}
    />,
  );
  return { onOpen, onToggle, controller: () => controller };
}

test("a click folds a section and opens a leaf, a double click keeps it", () => {
  const { onOpen, onToggle } = tree();
  fireEvent.click(screen.getByText("Config"));
  expect(onToggle).toHaveBeenCalledWith("config");
  fireEvent.click(screen.getByText("Pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", false);
  fireEvent.doubleClick(screen.getByText("Pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", true);
  expect(screen.queryByRole("treeitem", { name: /Pinned/ })).toBeNull();
});

test("before the cursor reaches a row, the active descendant is no heading", () => {
  tree();
  expect(
    screen.getByRole("tree").getAttribute("aria-activedescendant"),
  ).toBeNull();
});

test("the cursor passes headings by, Left goes to the parent, Right opens a closed section", () => {
  const { onOpen, onToggle, controller } = tree();
  act(() => {
    controller()?.moveToEdge("first");
  });
  act(() => {
    controller()?.activate();
  });
  expect(onOpen).toHaveBeenLastCalledWith("failing", false);
  act(() => {
    controller()?.move(2);
  });
  act(() => {
    controller()?.collapse?.();
  });
  act(() => {
    controller()?.collapse?.();
  });
  expect(onToggle).toHaveBeenLastCalledWith("workloads");
  act(() => {
    controller()?.moveToEdge("last");
  });
  act(() => {
    controller()?.expand?.();
  });
  expect(onToggle).toHaveBeenLastCalledWith("config");
});

test("the active row keeps its tint under the pointer, the others take the hover", () => {
  render(
    <Tree
      label="Resources"
      rows={ROWS}
      active="pods"
      onOpen={vi.fn()}
      onToggle={vi.fn()}
    />,
  );
  const row = (name: string) => screen.getByRole("treeitem", { name });
  expect(row("Pods").className).not.toContain("hover:before:bg-row-hover");
  expect(row("Failing pods").className).toContain("hover:before:bg-row-hover");
});

const TWICE: readonly TreeRow[] = [
  { id: "pinned:pods", address: "pods", depth: 0, label: "Pinned pods" },
  { id: "pods", depth: 0, label: "Pods" },
];

test("two rows that open one address both show as active when it is, and each opens it", () => {
  const onOpen = vi.fn();
  render(
    <Tree
      label="Resources"
      rows={TWICE}
      active="pods"
      onOpen={onOpen}
      onToggle={vi.fn()}
    />,
  );
  const row = (name: string) => screen.getByRole("treeitem", { name });
  expect(row("Pinned pods").getAttribute("aria-selected")).toBe("true");
  expect(row("Pods").getAttribute("aria-selected")).toBe("true");
  fireEvent.click(row("Pinned pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", false);
  fireEvent.doubleClick(row("Pinned pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", true);
});

test("the cursor stays on the row that was clicked among rows that open one address", () => {
  render(
    <Tree
      label="Resources"
      rows={TWICE}
      active="pods"
      onOpen={vi.fn()}
      onToggle={vi.fn()}
    />,
  );
  const tree = screen.getByRole("tree");
  expect(tree.getAttribute("aria-activedescendant")).toBe(
    screen.getByRole("treeitem", { name: "Pinned pods" }).id,
  );
  fireEvent.click(screen.getByRole("treeitem", { name: "Pods" }));
  expect(tree.getAttribute("aria-activedescendant")).toBe(
    screen.getByRole("treeitem", { name: "Pods" }).id,
  );
});

test("a key opens a row's address, not its id", () => {
  const onOpen = vi.fn();
  let controller: ListController | undefined;
  render(
    <Tree
      label="Resources"
      rows={TWICE}
      onOpen={onOpen}
      onToggle={vi.fn()}
      register={(_, registered) => {
        controller = registered;
        return () => undefined;
      }}
    />,
  );
  act(() => {
    controller?.moveToEdge("first");
  });
  act(() => {
    controller?.activate();
  });
  expect(onOpen).toHaveBeenLastCalledWith("pods", false);
});
