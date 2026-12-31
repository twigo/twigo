import { act } from "@testing-library/react";
import { afterAll, afterEach, beforeAll } from "vitest";
import { STAGE_COPIES } from "../src/lib/stage";

const observers = new Set<Observer>();

/** Whether `withScreenSize` has laid the elements out, which a browser's observer reports as it starts to observe them. */
let laidOut = false;

/**
 * jsdom lays nothing out, so its ResizeObserver reports only when a test says
 * the layout changed, or, on a screen, also when an element is observed, and
 * then, as a browser's, only the sizes that changed since it last reported
 * them.
 */
class Observer implements ResizeObserver {
  readonly targets = new Map<Element, string | undefined>();

  constructor(readonly report: ResizeObserverCallback) {
    observers.add(this);
  }

  observe(target: Element) {
    observers.add(this);
    this.targets.set(target, undefined);
    if (laidOut) this.#changed(target);
  }

  unobserve(target: Element) {
    this.targets.delete(target);
  }

  disconnect() {
    this.targets.clear();
    observers.delete(this);
  }

  changed(): void {
    for (const target of [...this.targets.keys()]) this.#changed(target);
  }

  reports(target: Element): void {
    this.targets.set(target, sizeOf(target));
    this.report([entry(target)], this);
  }

  #changed(target: Element): void {
    if (sizeOf(target) !== this.targets.get(target)) this.reports(target);
  }
}

export { Observer as ResizeObserver };

const sizeOf = (target: Element) =>
  target instanceof HTMLElement
    ? `${String(target.clientWidth)} ${String(target.clientHeight)} ${String(target.offsetHeight)}`
    : "";

const entry = (target: Element) =>
  ({
    target,
    contentRect: new DOMRectReadOnly(
      0,
      0,
      target.clientWidth,
      target.clientHeight,
    ),
  }) as ResizeObserverEntry;

export function resize(): void {
  for (const observer of [...observers]) observer.changed();
}

/**
 * Lays every element out `width` wide, or as wide as `width` says of it, and
 * 600 high, as the observers of the file's tests see them, until a test sizes
 * one with `resize`.
 */
export function withScreenSize(
  width: number | ((element: HTMLElement) => number) = 800,
) {
  const unsized = globalThis.ResizeObserver;
  const widths = new Map<Element, number>();
  beforeAll(() => {
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get: () => 600,
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get(this: HTMLElement) {
        const said = widths.get(this);
        if (said !== undefined) return said;
        if (typeof width === "function") return width(this);
        // The hidden copy of a part's stage, which any screen has room for.
        return this.parentElement?.className === STAGE_COPIES ? 1 : width;
      },
    });
    globalThis.ResizeObserver = Observer;
    laidOut = true;
  });
  afterAll(() => {
    Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    globalThis.ResizeObserver = unsized;
    laidOut = false;
  });
  afterEach(() => {
    widths.clear();
    observers.clear();
  });
  return {
    resize(target: Element, to: number) {
      widths.set(target, to);
      act(() => {
        // The frame that a width hook asks for comes as the report ends.
        const frames: FrameRequestCallback[] = [];
        const request = globalThis.requestAnimationFrame;
        globalThis.requestAnimationFrame = (frame) => frames.push(frame);
        try {
          for (const observer of [...observers]) {
            if (observer.targets.has(target)) observer.reports(target);
          }
        } finally {
          globalThis.requestAnimationFrame = request;
        }
        for (const frame of frames) frame(0);
      });
    },
  };
}
