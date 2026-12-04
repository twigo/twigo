import { act, cleanup, render, screen } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach, describe, expect, test, vi } from "vitest";
import { notify } from "../src/components/notify";
import { Toaster } from "../src/components/toast";

/**
 * Sonner keeps its toasts in a state of its own that a test's cleanup does not
 * reset, and a `Toaster` that mounts shows the toasts still there, so a test
 * would meet the ones of the test before it. Each package's setup runs this
 * after every test.
 */
export function dismissToasts(): void {
  toast.dismiss();
}

/**
 * The tests that hold a package's setup to `dismissToasts`: the first leaves
 * a toast up, the second mounts a `Toaster` and finds none. They run in
 * order, whatever the shuffle.
 */
export function checkToastsDismissed(): void {
  describe("the toasts of a test", { shuffle: false }, () => {
    afterEach(() => {
      cleanup();
      vi.useRealTimers();
    });

    test("a toast is left up when its test ends", async () => {
      vi.useFakeTimers();
      render(<Toaster />);
      act(() => {
        notify.error("Left up");
      });
      await act(() => vi.advanceTimersByTimeAsync(100));
      expect(screen.getByRole("alert").textContent).toBe("Left up");
    });

    test("the next test's Toaster shows none of it", async () => {
      vi.useFakeTimers();
      render(<Toaster />);
      await act(() => vi.advanceTimersByTimeAsync(100));
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });
}
