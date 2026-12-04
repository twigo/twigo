import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useNow, useNowAs } from "./useNow";

function setHidden(hidden: boolean) {
  vi.spyOn(document, "hidden", "get").mockReturnValue(hidden);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

function advance(ms: number) {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(0);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

test("the time refreshes while the document is visible", () => {
  const { result } = renderHook(() => useNow());
  advance(1000);
  expect(result.current).toBe(1000);
  advance(1000);
  expect(result.current).toBe(2000);
});

test("a hidden document renders nothing until it is visible again, and then shows the time at once", () => {
  let renders = 0;
  const { result } = renderHook(() => {
    renders++;
    return useNow();
  });
  setHidden(true);
  const before = renders;
  advance(5000);
  expect(renders).toBe(before);
  expect(vi.getTimerCount()).toBe(0);

  setHidden(false);
  expect(result.current).toBe(5000);
  advance(1000);
  expect(result.current).toBe(6000);
});

test("a hook mounted in a hidden document starts no timer", () => {
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  renderHook(() => useNow());
  expect(vi.getTimerCount()).toBe(0);
});

test("unmounting stops the timer and the listener", () => {
  const { unmount } = renderHook(() => useNow());
  unmount();
  expect(vi.getTimerCount()).toBe(0);
  setHidden(false);
  expect(vi.getTimerCount()).toBe(0);
});

test("every hook shares one timer until the last unmounts", () => {
  const first = renderHook(() => useNow());
  const second = renderHook(() => useNow());
  expect(vi.getTimerCount()).toBe(1);
  advance(1000);
  expect(first.result.current).toBe(1000);
  expect(second.result.current).toBe(1000);
  first.unmount();
  expect(vi.getTimerCount()).toBe(1);
  second.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

test("a read of the time draws again only when its result changes, on the timer every other hook shares", () => {
  let renders = 0;
  const minute = renderHook(() => {
    renders++;
    return useNowAs((now) => Math.floor(now / 60_000));
  });
  const second = renderHook(() => useNow());
  expect(vi.getTimerCount()).toBe(1);
  const before = renders;
  advance(59_000);
  expect(renders).toBe(before);
  expect(second.result.current).toBe(59_000);
  advance(1000);
  expect(minute.result.current).toBe(1);
  expect(renders).toBe(before + 1);
});

test("React's two reads of a snapshot agree, though the clock crossed a second between them", () => {
  const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.setSystemTime(999);
  const { result } = renderHook(() =>
    useNowAs((now) => {
      vi.setSystemTime(Date.now() + 1);
      return Math.floor(now / 1000);
    }),
  );
  expect(result.current).toBe(0);
  expect(error).not.toHaveBeenCalled();
});

test("a read in a later task sees the clock, whether a timer runs or not", async () => {
  renderHook(() => useNowAs((now) => now));
  advance(1400);
  await Promise.resolve();
  expect(renderHook(() => useNowAs((now) => now)).result.current).toBe(1400);

  cleanup();
  advance(5000);
  await Promise.resolve();
  expect(vi.getTimerCount()).toBe(0);
  expect(renderHook(() => useNowAs((now) => now)).result.current).toBe(6400);
});
