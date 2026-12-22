import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Box } from "lucide-react";
import { afterAll, afterEach, beforeAll, expect, test, vi } from "vitest";
import type { ListController } from "../lib/list";
import { PlaceList, type PlaceRow } from "./PlaceList";

const scrolled = vi.fn<(element: Element) => void>();

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn(function (this: Element) {
    scrolled(this);
  });
});

afterAll(() => {
  Reflect.deleteProperty(Element.prototype, "scrollIntoView");
});

afterEach(() => {
  cleanup();
  scrolled.mockReset();
});

const place = (
  id: string,
  extra: Partial<Extract<PlaceRow, { kind: "place" }>> = {},
): PlaceRow => ({
  kind: "place",
  id,
  address: id,
  label: id,
  icon: Box,
  ...extra,
});

const ROWS: readonly PlaceRow[] = [
  place("home", { label: "Home" }),
  { kind: "caption", id: "workloads", label: "Workloads", open: true },
  {
    kind: "group",
    id: "batch",
    parent: "workloads",
    label: "batch.io",
    letter: "B",
    open: true,
  },
  place("jobs", { label: "Jobs", parent: "batch" }),
  place("pods", { label: "Pods", parent: "workloads" }),
  {
    kind: "caption",
    id: "config",
    label: "Config",
    open: false,
    numbers: { marked: { tone: "error", count: 2, word: "failing" } },
  },
];

function list(rows = ROWS, active?: string) {
  const onOpen = vi.fn();
  const onToggle = vi.fn();
  const onToggleEmpty = vi.fn();
  let controller: ListController | undefined;
  const element = (shown: readonly PlaceRow[], at = active) => (
    <PlaceList
      label="Places"
      rows={shown}
      {...(at !== undefined && { active: at })}
      onOpen={onOpen}
      onToggle={onToggle}
      onToggleEmpty={onToggleEmpty}
      register={(_, registered) => {
        controller = registered;
        return () => undefined;
      }}
    />
  );
  const rendered = render(element(rows));
  return {
    onOpen,
    onToggle,
    onToggleEmpty,
    move: (run: (controller: ListController) => void) => {
      act(() => {
        if (controller) run(controller);
      });
    },
    show: (shown: readonly PlaceRow[], at = active) => {
      rendered.rerender(element(shown, at));
    },
  };
}

const row = (name: string) => screen.getByRole("treeitem", { name });

const cursorRow = () =>
  screen.getByRole("tree").getAttribute("aria-activedescendant");

test("a click folds a caption or a group and opens a place, a double click keeps it", () => {
  const { onOpen, onToggle } = list();
  fireEvent.click(row("Workloads"));
  expect(onToggle).toHaveBeenLastCalledWith("workloads");
  fireEvent.click(row("batch.io"));
  expect(onToggle).toHaveBeenLastCalledWith("batch");
  fireEvent.click(row("Pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", false);
  fireEvent.doubleClick(row("Pods"));
  expect(onOpen).toHaveBeenLastCalledWith("pods", true);
});

test("the cursor starts on the active place, and every row that opens it shows as active", () => {
  list(
    [...ROWS, place("pinned", { address: "pods", label: "Pinned" })],
    "pods",
  );
  expect(cursorRow()).toBe(row("Pods").id);
  expect(row("Pods").getAttribute("aria-selected")).toBe("true");
  expect(row("Pinned").getAttribute("aria-selected")).toBe("true");
});

test("Left goes to the parent, Right to the first row within, and each opens or folds a group", () => {
  const { onOpen, onToggle, move } = list(ROWS, "jobs");
  move((list) => {
    list.collapse?.();
  });
  expect(cursorRow()).toBe(row("batch.io").id);
  move((list) => {
    list.collapse?.();
  });
  expect(onToggle).toHaveBeenLastCalledWith("batch");
  move((list) => {
    list.expand?.();
  });
  expect(cursorRow()).toBe(row("Jobs").id);
  move((list) => {
    list.activate();
  });
  expect(onOpen).toHaveBeenLastCalledWith("jobs", false);
  move((list) => {
    list.moveToEdge("last");
  });
  move((list) => {
    list.expand?.();
  });
  expect(onToggle).toHaveBeenLastCalledWith("config");
  move((list) => {
    list.move(-5);
  });
  move((list) => {
    list.activate();
  });
  expect(onOpen).toHaveBeenLastCalledWith("home", false);
});

test("a row reads its count in the tone with its word, then its total, and not its hint", () => {
  list([
    place("pods", {
      label: "Pods",
      hint: ":po",
      numbers: {
        marked: { tone: "error", count: 3, word: "failing" },
        total: 5031,
      },
    }),
    place("jobs", { label: "Jobs", detail: "Failing", numbers: { total: 0 } }),
    place("forwards", {
      label: "Port forwards",
      numbers: { marked: { tone: "ok", count: 2, word: "running" } },
    }),
  ]);
  expect(row("Pods 3 failing 5,031")).not.toBeNull();
  expect(row("Jobs Failing 0")).not.toBeNull();
  expect(row("Port forwards 2 running")).not.toBeNull();
});

test("a folded caption says the numbers that sum it up", () => {
  list();
  expect(row("Config 2 failing")).not.toBeNull();
});

test("numbers that are out of date dim", () => {
  const { show } = list([
    place("pods", { numbers: { total: 7, stale: true } }),
  ]);
  const dims = () =>
    screen.getByText("7").parentElement?.classList.contains("opacity-50");
  expect(dims()).toBe(true);
  show([place("pods", { numbers: { total: 7 } })]);
  expect(dims()).toBe(false);
});

test("an open caption's button shows and hides its empty places", () => {
  const open = (shown: boolean): PlaceRow[] => [
    {
      kind: "caption",
      id: "workloads",
      label: "Workloads",
      open: true,
      empty: { count: 4, shown },
    },
  ];
  const { onToggle, onToggleEmpty, show } = list(open(false));
  fireEvent.click(screen.getByRole("button", { name: "4 empty" }));
  expect(onToggleEmpty).toHaveBeenLastCalledWith("workloads");
  expect(onToggle).not.toHaveBeenCalled();
  show(open(true));
  expect(screen.getByRole("button", { name: "Hide empty" })).not.toBeNull();
});

test("Enter and Space on the empty button are not the list's keys", () => {
  const onKeyDown = vi.fn();
  window.addEventListener("keydown", onKeyDown);
  list([
    {
      kind: "caption",
      id: "workloads",
      label: "Workloads",
      open: true,
      empty: { count: 1, shown: false },
    },
  ]);
  const button = screen.getByRole("button", { name: "1 empty" });
  fireEvent.keyDown(button, { key: "Enter" });
  fireEvent.keyDown(button, { key: " " });
  expect(onKeyDown).not.toHaveBeenCalled();
  fireEvent.keyDown(button, { key: "j" });
  expect(onKeyDown).toHaveBeenCalledTimes(1);
  window.removeEventListener("keydown", onKeyDown);
});

test("Tab goes from the list to the button of the caption that has the cursor, and to no other", () => {
  const caption = (id: string): PlaceRow => ({
    kind: "caption",
    id,
    label: id,
    open: true,
    empty: { count: 1, shown: false },
  });
  const { move } = list([caption("a"), caption("b")]);
  const reached = () =>
    screen.getAllByRole("button").map((button) => button.tabIndex);
  expect(reached()).toEqual([0, -1]);
  move((list) => {
    list.move(1);
  });
  expect(reached()).toEqual([-1, 0]);
});

test("the focus of a caption's button goes to the list as the button goes", () => {
  const caption: PlaceRow = {
    kind: "caption",
    id: "workloads",
    label: "Workloads",
    open: true,
  };
  const { show } = list([
    { ...caption, empty: { count: 1, shown: false } },
    place("jobs", { parent: "workloads" }),
  ]);
  screen.getByRole("button", { name: "1 empty" }).focus();
  show([caption, place("jobs", { parent: "workloads" })]);
  expect(document.activeElement).toBe(screen.getByRole("tree"));
});

test("where the row with the cursor leaves, the one that comes in its place has it, and the last one where none does, and nothing scrolls", () => {
  const { show, move } = list(ROWS, "home");
  move((list) => {
    list.move(3);
  });
  expect(cursorRow()).toBe(row("Jobs").id);
  scrolled.mockReset();
  const without = ROWS.filter((each) => each.id !== "jobs");
  show(without, "home");
  expect(cursorRow()).toBe(row("Pods").id);
  show(without.slice(0, 2), "home");
  expect(cursorRow()).toBe(row("Workloads").id);
  expect(scrolled).not.toHaveBeenCalled();
});

const flat = (...ids: readonly string[]) => ids.map((id) => place(id));

test("where others leave with the cursor's row, the next that stood after it has the cursor, else the last before it, until its own row comes back", () => {
  const all = flat("a", "b", "c", "d", "e");
  const { show, move } = list(all);
  move((list) => {
    list.move(2);
  });
  expect(cursorRow()).toBe(row("c").id);
  show(flat("d", "e"));
  expect(cursorRow()).toBe(row("d").id);
  show(flat("a", "b"));
  expect(cursorRow()).toBe(row("b").id);
  show(all);
  expect(cursorRow()).toBe(row("c").id);
});

test("the row that stands in for the cursor's keeps the cursor once the person acts on it", () => {
  const all = flat("a", "b", "c");
  const { show, move, onOpen } = list(all);
  move((list) => {
    list.move(1);
  });
  show(flat("a", "c"));
  move((list) => {
    list.activate();
  });
  expect(onOpen).toHaveBeenLastCalledWith("c", false);
  show(all);
  expect(cursorRow()).toBe(row("c").id);
});

test("rows that come above the cursor or the active place scroll nothing", () => {
  const { show, move } = list(ROWS, "pods");
  expect(scrolled).toHaveBeenLastCalledWith(row("Pods"));
  move((list) => {
    list.move(1);
  });
  expect(scrolled).toHaveBeenLastCalledWith(row("Config 2 failing"));
  scrolled.mockReset();
  show([place("new"), ...ROWS]);
  expect(scrolled).not.toHaveBeenCalled();
});

test("another active place scrolls into view, and one that comes late does once", () => {
  const without = ROWS.filter((each) => each.id !== "pods");
  const { show } = list(without, "pods");
  expect(scrolled).not.toHaveBeenCalled();
  show(ROWS);
  expect(scrolled).toHaveBeenLastCalledWith(row("Pods"));
  scrolled.mockReset();
  show(ROWS, "home");
  expect(scrolled).toHaveBeenLastCalledWith(row("Home"));
});
