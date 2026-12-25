import { afterEach, beforeEach, expect, test } from "vitest";
import { fitWidth } from "./fit";

beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "getBoundingClientRect", {
    configurable: true,
    value(this: HTMLElement) {
      const free = this.style.width === "max-content";
      const width = Number(free ? this.dataset.natural : this.dataset.cut);
      return new DOMRect(0, 0, width, 18);
    },
  });
});

afterEach(() => {
  Reflect.deleteProperty(HTMLElement.prototype, "getBoundingClientRect");
  document.body.replaceChildren();
});

function grid(
  title: number | { natural: number; cut: number },
  cells: readonly (
    number | { natural: number; cut?: number; margin?: string }
  )[],
): HTMLElement {
  const element = document.createElement("div");
  const header = document.createElement("span");
  header.dataset.fitHeader = "Name";
  const { natural, cut } =
    typeof title === "number" ? { natural: title, cut: title } : title;
  header.dataset.natural = String(natural);
  header.dataset.cut = String(cut);
  element.append(header);
  for (const width of cells) {
    const {
      natural,
      cut = natural,
      margin = "",
    } = typeof width === "number" ? { natural: width } : width;
    const cell = document.createElement("span");
    cell.dataset.fit = "Name";
    cell.dataset.natural = String(natural);
    cell.dataset.cut = String(cut);
    cell.style.margin = margin;
    element.append(cell);
  }
  document.body.append(element);
  return element;
}

test("a fit gives the header its title, padding, sort arrow and right border, and a cell its content and padding", () => {
  expect(fitWidth(grid(100, [60]), "Name")).toBe(133);
  expect(fitWidth(grid(40, [150.2]), "Name")).toBe(167);
  expect(fitWidth(grid(4, [10]), "Name")).toBe(48);
});

test("a fit counts a cut title whole, and its fraction of a pixel", () => {
  expect(fitWidth(grid({ natural: 37.4, cut: 30 }, []), "Name")).toBe(71);
});

test("a fit counts a cut cell whole, and without its content's negative margins", () => {
  expect(fitWidth(grid(40, [{ natural: 180, cut: 100 }]), "Name")).toBe(196);
  expect(
    fitWidth(grid(40, [{ natural: 68, margin: "0px -4px" }]), "Name"),
  ).toBe(76);
});

test("a fit counts what a tree's first cell draws before its content", () => {
  const element = grid(40, [{ natural: 100 }, { natural: 90 }]);
  const [, , child] = element.children;
  (child as HTMLElement).dataset.inset = "42";
  expect(fitWidth(element, "Name")).toBe(148);
});

test("a fit leaves the grid as it found it", () => {
  const element = grid(40, [60, 70]);
  fitWidth(element, "Name");
  expect(element.children).toHaveLength(3);
});
