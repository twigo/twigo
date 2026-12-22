import { describe, expect, test } from "vitest";
import { ResizeObserver, resize, withScreenSize } from "./resize";

function observed(into: number[][]) {
  const target = document.createElement("div");
  const observer = new ResizeObserver((entries) => {
    into.push(entries.map((entry) => entry.contentRect.width));
  });
  observer.observe(target);
  return { target, observer };
}

const sized = (target: Element, width: number) => {
  Object.defineProperty(target, "clientWidth", {
    configurable: true,
    value: width,
  });
};

test("off a screen an observer reports only when a test says the layout changed, the first time whatever the size, and then what changed, until it disconnects", () => {
  const reports: number[][] = [];
  const { target, observer } = observed(reports);
  expect(reports).toEqual([]);
  resize();
  expect(reports).toEqual([[0]]);
  resize();
  expect(reports).toEqual([[0]]);
  sized(target, 300);
  resize();
  expect(reports).toEqual([[0], [300]]);
  observer.disconnect();
  sized(target, 400);
  resize();
  expect(reports).toEqual([[0], [300]]);
  observer.observe(target);
  resize();
  expect(reports).toEqual([[0], [300], [400]]);
});

describe("on a screen", () => {
  const screen = withScreenSize(900);

  test("an observer reports the size an element has as it is observed, and one that is sized again", () => {
    const reports: number[][] = [];
    const { target } = observed(reports);
    expect(reports).toEqual([[900]]);
    screen.resize(target, 500);
    expect(reports).toEqual([[900], [500]]);
    screen.resize(target, 500);
    expect(reports).toEqual([[900], [500], [500]]);
  });
});

describe("on a screen that lays each element out by itself", () => {
  const screen = withScreenSize((element) => 10 * element.textContent.length);

  test("an element is as wide as the screen says of it, until it is sized", () => {
    const element = document.createElement("div");
    element.textContent = "abcd";
    expect(element.clientWidth).toBe(40);
    screen.resize(element, 500);
    expect(element.clientWidth).toBe(500);
  });
});
