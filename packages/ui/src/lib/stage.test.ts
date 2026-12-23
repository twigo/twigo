import { renderHook } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { fitStage, useChildWidths, useClientWidth } from "./stage";

const unobserved = globalThis.ResizeObserver;
const framed = {
  request: globalThis.requestAnimationFrame,
  cancel: globalThis.cancelAnimationFrame,
};

afterEach(() => {
  globalThis.ResizeObserver = unobserved;
  globalThis.requestAnimationFrame = framed.request;
  globalThis.cancelAnimationFrame = framed.cancel;
});

function frames() {
  const pending = new Map<number, FrameRequestCallback>();
  let last = 0;
  globalThis.requestAnimationFrame = (callback) => {
    pending.set(++last, callback);
    return last;
  };
  globalThis.cancelAnimationFrame = (id) => {
    pending.delete(id);
  };
  return {
    pending: () => pending.size,
    run: () => {
      for (const [id, callback] of [...pending]) {
        pending.delete(id);
        callback(0);
      }
    },
  };
}

function observers() {
  const callbacks: ResizeObserverCallback[] = [];
  globalThis.ResizeObserver = class {
    constructor(callback: ResizeObserverCallback) {
      callbacks.push(callback);
    }
    observe() {
      return undefined;
    }
    unobserve() {
      return undefined;
    }
    disconnect() {
      return undefined;
    }
  };
  return () => {
    for (const callback of callbacks) callback([], {} as ResizeObserver);
  };
}

async function readAround<T>(
  result: { readonly current: T },
  deliver: () => void,
  frame: () => void,
): Promise<{ inDelivery: T; atFrame: T }> {
  const react = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  react.IS_REACT_ACT_ENVIRONMENT = false;
  deliver();
  await Promise.resolve();
  await Promise.resolve();
  const inDelivery = result.current;
  frame();
  const atFrame = result.current;
  react.IS_REACT_ACT_ENVIRONMENT = true;
  return { inDelivery, atFrame };
}

function sized(width: number) {
  const element = document.createElement("div");
  const sizes = { width };
  Object.defineProperty(element, "clientWidth", { get: () => sizes.width });
  return { element, sizes };
}

const needs = [400, 330, 250, 180];

test("a part takes the fullest of its stages whose width fits, the last when none does", () => {
  expect(fitStage(needs, 500, 0)).toBe(0);
  expect(fitStage(needs, 401, 0)).toBe(0);
  expect(fitStage(needs, 400, 0)).toBe(1);
  expect(fitStage(needs, 331, 0)).toBe(1);
  expect(fitStage(needs, 251, 0)).toBe(2);
  expect(fitStage(needs, 181, 0)).toBe(3);
  expect(fitStage(needs, 100, 0)).toBe(3);
});

test("a stage holds a pixel for the two widths each rounded to one", () => {
  expect(fitStage([100, 80], 101, 0)).toBe(0);
  expect(fitStage([100, 80], 100, 0)).toBe(1);
});

test("a fuller stage comes back only with 16 px to spare", () => {
  expect(fitStage(needs, 400 + 1 + 15, 1)).toBe(1);
  expect(fitStage(needs, 400 + 1 + 16, 1)).toBe(0);
  expect(fitStage(needs, 330 + 1 + 15, 2)).toBe(2);
  expect(fitStage(needs, 330 + 1 + 16, 2)).toBe(1);
  expect(fitStage(needs, 400 + 1 + 16, 2)).toBe(0);
});

test("the stage stays as it was until the room and every stage are measured", () => {
  expect(fitStage(needs, 0, 2)).toBe(2);
  expect(fitStage([], 300, 1)).toBe(1);
  expect(fitStage([400, 0, 250, 180], 300, 1)).toBe(1);
});

test("a resize of an element is drawn at the start of the next frame, not in the observer's microtasks", async () => {
  const deliver = observers();
  const next = frames();
  const { element, sizes } = sized(100);
  const { result } = renderHook(() => useClientWidth(element));
  expect(result.current).toBe(100);
  sizes.width = 160;
  const read = await readAround(result, deliver, next.run);
  expect(read).toEqual({ inDelivery: 100, atFrame: 160 });
});

test("a resize of the children of a box is drawn at the start of the next frame, not in the observer's microtasks", async () => {
  const deliver = observers();
  const next = frames();
  const box = document.createElement("div");
  const children = [sized(100), sized(80)];
  for (const { element } of children) box.append(element);
  const { result } = renderHook(() => useChildWidths(box, "a pod"));
  expect(result.current).toEqual([100, 80]);
  const [first] = children;
  if (first) first.sizes.width = 130;
  const read = await readAround(result, deliver, next.run);
  expect(read).toEqual({ inDelivery: [100, 80], atFrame: [130, 80] });
});

test("a frame still waiting when the element of a hook goes is cancelled", () => {
  const deliver = observers();
  const next = frames();
  const { element, sizes } = sized(100);
  const box = document.createElement("div");
  const child = sized(80);
  box.append(child.element);
  const { unmount } = renderHook(() => [
    useClientWidth(element),
    useChildWidths(box, "a pod"),
  ]);
  sizes.width = 160;
  child.sizes.width = 130;
  deliver();
  expect(next.pending()).toBe(2);
  unmount();
  expect(next.pending()).toBe(0);
});
